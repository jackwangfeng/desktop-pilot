// The receiver owns its WASM memory. Never share mutable frame bytes with the UI.
export async function createDecoder() {
  const response = await fetch("/pilot_web.wasm", { mode: "same-origin" });
  if (!response.ok) throw new Error("decoder_unavailable");
  const { instance } = await WebAssembly.instantiate(await response.arrayBuffer(), {});
  const wasm = instance.exports;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  return {
    decode(jsonString, raw = false) {
      if (typeof jsonString !== "string" || jsonString.length > 40 * 1024 * 1024) {
        throw new Error("invalid_input");
      }
      const bytes = encoder.encode(jsonString);
      const ptr = wasm.prepare(bytes.length);
      if (!ptr) throw new Error("invalid_size");
      new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
      const ok = wasm.decode();
      const metadata = decoder.decode(
        new Uint8Array(wasm.memory.buffer, wasm.metadata(), wasm.metadata_len())
      );
      if (!ok) throw new Error(metadata);
      const { width, height, ...frame } = JSON.parse(metadata);
      if (raw) return { ...frame, width, height, rgba: frame.kind === "same" ? new Uint8Array() : new Uint8Array(wasm.memory.buffer, wasm.pixels(), width * height * 4).slice() };
      const pixels = new Uint8ClampedArray(wasm.memory.buffer, wasm.pixels(), width * height * 4);
      return { ...frame, image: new ImageData(pixels.slice(), width, height) };
    },
    pcm() {
      // Borrow only until the next prepare/decode/reset on this WASM instance.
      return new DataView(wasm.memory.buffer, wasm.pcm(), wasm.pcm_len());
    },
    reset() { wasm.reset(); }
  };
}

// Flutter uses hash routing. Keep the bearer in memory, outside HTTP URLs.
const fragment = globalThis.location?.hash.slice(1) ?? "";
const direct = fragment.startsWith("web=");
const pilotToken = direct ? fragment.slice(4) : fragment;
if (direct) history.replaceState(null, "", location.pathname);

// One outstanding request. A failed input batch must never be replayed.
function liveSocket() {
  let socket, pending;
  function close() {
    const old = socket;
    socket = null;
    old?.close();
    pending?.reject(new Error("disconnected"));
    pending = null;
  }
  function request(body) {
    return new Promise((resolve, reject) => {
      if (pending) return reject(new Error("busy"));
      pending = { resolve, reject };
      if (socket?.readyState === WebSocket.OPEN) {
        socket.send(body);
        return;
      }
      const ws = socket = new WebSocket("wss://" + location.host + "/live");
      ws.binaryType = "arraybuffer";
      ws.onopen = () => { if (socket === ws) ws.send(body); };
      ws.onmessage = e => {
        if (socket !== ws) return;
        if (!pending || !(e.data instanceof ArrayBuffer)) return close();
        pending.resolve(e.data);
        pending = null;
      };
      ws.onerror = ws.onclose = () => { if (socket === ws) close(); };
    });
  }
  return { request, close };
}

function cursorUrl(packet) {
  if (!packet?.length) return "";
  const [w,h,x,y,encoded] = packet;
  if (!w || !h || x >= w || y >= h) return "";
  const bgra = atob(encoded);
  if (bgra.length !== w*h*4) return "";
  const canvas = document.createElement("canvas");
  canvas.width = w; canvas.height = h;
  const ctx = canvas.getContext("2d");
  const image = ctx.createImageData(w,h);
  for (let i=0;i<bgra.length;i+=4) {
    for (const c of [0,1,2,3]) image.data[i+c] = bgra.charCodeAt(i+[2,1,0,3][c]);
  }
  ctx.putImageData(image,0,0);
  return 'url("' + canvas.toDataURL() + '") ' + x + ' ' + y + ', default';
}
globalThis.pilotCursor = value => {
  let style = document.getElementById("pilot-pointer");
  if (!style) {
    style = document.createElement("style");
    style.id = "pilot-pointer";
    document.head.appendChild(style);
  }
  style.textContent = value ? 'body, flutter-view {cursor:' + value + ' !important}' : '';
};
// The speaker button is the only path that creates an AudioContext. Schedule
// contiguous chunks against the audio clock, with a short lead after underruns.
function speaker() {
  let ctx, next = 0;
  const queued = new Set();
  function flush() {
    for (const source of queued) source.stop();
    queued.clear();
    next = 0;
  }
  function stop() {
    flush();
    ctx?.close().catch(() => {});
    ctx = null;
  }
  function start() {
    try {
      const active = ctx = new AudioContext({ latencyHint: "interactive" });
      active.resume().catch(() => { if (active === ctx) stop(); });
      return true;
    } catch {
      stop();
      return false;
    }
  }
  function play(pcm) {
    if (!ctx || ctx.state !== "running" || !pcm.byteLength) return;
    const buffer = ctx.createBuffer(1, pcm.byteLength / 2, 24000);
    const samples = buffer.getChannelData(0);
    for (let i = 0; i < samples.length; ++i)
      samples[i] = pcm.getInt16(2*i, true) / 32768;
    const now = ctx.currentTime;
    if (next + buffer.duration > now + 0.240) flush();
    if (next <= now) next = now + 0.060;
    const source = ctx.createBufferSource();
    source.buffer = buffer;
    source.connect(ctx.destination);
    source.onended = () => queued.delete(source);
    queued.add(source);
    source.start(next);
    next += buffer.duration;
  }
  return { start, stop, play, enabled: () => !!ctx };
}

globalThis.pilotOpen = async function () {
  if (!pilotToken) throw new Error("missing_token");
  if (direct && (location.protocol !== "https:" || !/^[a-f0-9]{64}$/.test(pilotToken)))
    throw new Error("invalid_invitation");
  const decoder = await createDecoder();
  const live = direct ? liveSocket() : null;
  const output = speaker();
  let current, cursor = "", soundModes = false;
  function reset() {
    output.stop();
    soundModes = false;
    current?.abort();
    live?.close();
    decoder.reset();
    cursor = "";
  }
  return {
    startAudio: output.start, stopAudio: output.stop,
    async read(base, inputJson, quality) {
      current = new AbortController();
      const timer = setTimeout(() => { current?.abort(); live?.close(); }, 10000);
      try {
        const msg = { op: "live", base: base ?? null };
        let data;
        if (live) {
          msg.token = pilotToken;
          if (quality && base != null) msg.quality = quality;
          if (soundModes && base != null) msg.sound = output.enabled() ? "delta" : "mute";
          if (inputJson) msg.input = JSON.parse(inputJson);
          data = await live.request(JSON.stringify(msg));
        } else {
          if (inputJson) throw new Error("read_only");
          const response = await fetch("/frame", {
            method: "POST", mode: "same-origin", redirect: "error", cache: "no-store",
            signal: current.signal,
            headers: { "Content-Type": "application/json", "X-Pilot": pilotToken },
            body: JSON.stringify(msg),
          });
          if (!response.ok) throw new Error("http_" + response.status);
          data = await response.arrayBuffer();
        }
        if (data.byteLength > 40 * 1024 * 1024) throw new Error("input_too_large");
        const text = new TextDecoder().decode(data);
        if (data.byteLength < 256) {
          const reply = JSON.parse(text);
          if (reply.ok === false) throw new Error(reply.error);
        }
        const result = decoder.decode(text, true);
        result.clipboard = direct && result.clipboard === true;
        if (!result.clipboard) result.clipText = null;
        soundModes = result.soundModes === true;
        result.audio = direct && result.audio === true;
        if (result.audio) output.play(decoder.pcm());
        else output.stop();
        if (result.cursor != null) cursor = cursorUrl(result.cursor);
        return {
          ...result, displayModes: direct && result.displayModes ? JSON.stringify(result.displayModes) : null, cursor, control: direct && result.control,
          controls: result.controls.length, bytes: data.byteLength, title: result.window.title,
        };
      } finally {
        clearTimeout(timer);
        current = null;
      }
    },
    reset, close: reset,
  };
};
if (globalThis.document) document.addEventListener("contextmenu", e => e.preventDefault());
