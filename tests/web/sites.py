"""Live Chrome pages with a shared visible control table and private state checks."""

import asyncio
import base64
import fcntl
import json
import os
import sys
import time
from pathlib import Path

from chrome import chrome
from desktop_agent import translate
from field import FIELD, REQUIRED
from freefall.elements import parse_table
from freefall_trial import trial
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from timing import start_timer
from web_stream import run

# No selectors or state tests are sent to either model.
CASES = {
    **FIELD,
    "soup": (
        "https://www.calculatorsoup.com/calculators/math/basic.php",
        "Use the calculator buttons to add 6 and 9, then press equals. Leave the answer displayed.",
        "Number(document.querySelector('#cs_display').value)===15",
    ),
    "miles": (
        "https://www.metric-conversions.org/length/kilometers-to-miles.htm",
        "Replace the current distance with 10 kilometers and leave the result in miles displayed.",
        "Number(document.querySelector('#arg').value)===10 && document.body.innerText.includes('6.21')",
    ),
    "wolf": (
        "https://www.wolframalpha.com/",
        "Put the words solar eclipse into the query field without running the query. Leave the text there.",
        "[...document.querySelectorAll('textarea')].some(e=>e.offsetWidth && e.value==='solar eclipse')",
    ),
    "geo": (
        "https://www.geogebra.org/scientific",
        "Open the scientific calculator settings with the gear button. Leave the settings panel open.",
        "/Angle Unit|Rounding|Decimal Places|Degrees|Radians/i.test(document.body.innerText)",
    ),
    "calc": (
        "https://www.calculator.net/",
        "Use the calculator buttons to compute 8 times 7. Leave the result displayed.",
        "document.querySelector('#sciOutPut').innerText.trim() === '56'",
    ),
    "length": (
        "https://www.unitconverters.net/length-converter.html",
        "Convert 3200 meters to kilometers. Leave the result visible.",
        "+ucfrom.value===3200 && +ucto.value===3.2 && ucfromunit.value.startsWith('meter ') && uctounit.value.startsWith('kilometer ')",
    ),
    "wiki": (
        "https://www.wikipedia.org/",
        "Expand the list of languages using Read Wikipedia in your language. Leave it expanded.",
        "document.querySelector('#js-lang-list-button').getAttribute('aria-expanded')==='true'",
    ),
    "date": (
        "https://www.timeanddate.com/date/duration.html",
        "Set the start date to 14 March 2027 and check Include end date. Leave the end date empty and do not calculate.",
        "+d1.value===14 && +m1.value===3 && +y1.value===2027 && ti.checked && !d2.value && !m2.value && !y2.value",
    ),
    "temp": (
        "https://www.rapidtables.com/convert/temperature/celsius-to-fahrenheit.html",
        "Use the preset button for 37 degrees Celsius to display its Fahrenheit equivalent.",
        "+document.querySelector('#x').value===37 && +document.querySelector('#y').value===98.6",
    ),
    "map": (
        "https://www.openstreetmap.org/",
        "Dismiss the Welcome to OpenStreetMap panel and enter Lisbon into the map search field. Leave it there without running the search.",
        "[...document.querySelectorAll('input')].some(e=>e.offsetWidth && e.value==='Lisbon') && ![...document.querySelectorAll('h1,h2,h3,h4')].some(e=>e.offsetWidth && e.innerText.includes('Welcome to OpenStreetMap') && e.getBoundingClientRect().bottom>0 && e.getBoundingClientRect().top<innerHeight)",
    ),
    "python": (
        "https://docs.python.org/3/",
        "Enter itertools into the Quick search box. Leave it there without running the search.",
        "[...document.querySelectorAll('input[name=q]')].some(e=>e.offsetWidth && e.value==='itertools')",
    ),
    "theme": (
        "https://www.w3schools.com/colors/colors_picker.asp",
        "Switch the website to dark mode using the theme control.",
        "document.body.classList.contains('darktheme') || document.documentElement.getAttribute('data-theme')==='dark'",
    ),
}
CONTROLS = r"""[...document.querySelectorAll('input,textarea,select,button,[role=button],[onclick],a[href],span')].flatMap(e=>{
if(e.tagName==='SPAN' && (e.closest('a,button,[role=button],label')||(!e.hasAttribute('onclick')&&getComputedStyle(e).cursor!=='pointer')||!e.innerText.trim()))return [];
const r=e.getBoundingClientRect();
let x=Math.round(r.x),y=Math.round(r.y),w=Math.round(r.width),h=Math.round(r.height);
if(!w||!h||e.type==='password'||e.type==='file'||e.closest('[inert],[aria-hidden=true]')||getComputedStyle(e).opacity==='0')return [];
const hit=(a,b)=>e.contains(document.elementFromPoint(a,b));
if(!hit(x+(w>>1),y+(h>>1))){
 // A partially covered button needs a visible patch, not a click through its cover.
 // Preserve a pixel guard around the hit point and recheck it before dispatch.
 if(!e.matches('button,[role=button],a[href]')||r.right<5||r.bottom<5||x>innerWidth-5||y>innerHeight-5)return [];
 const left=Math.max(0,Math.ceil(r.left))+2,right=Math.min(innerWidth,Math.floor(r.right))-3;
 const top=Math.max(0,Math.ceil(r.top))+2,bottom=Math.min(innerHeight,Math.floor(r.bottom))-3;
 if(left>right||top>bottom)return [];
 const mx=(left+right)>>1,my=(top+bottom)>>1;
 const p=[[mx,my],[left,my],[right,my],[mx,top],[mx,bottom],[left,top],[right,top],[left,bottom],[right,bottom]]
   .find(([a,b])=>Array.from({length:25},(_,i)=>i).every(i=>hit(a+i%5-2,b+Math.floor(i/5)-2)));
 if(!p)return [];
 x=p[0]-2;y=p[1]-2;w=h=5;
}
const role=({checkbox:'AXCheckBox',radio:'AXRadioButton',text:'AXTextField',search:'AXSearchField',number:'AXTextField',textarea:'AXTextArea','select-one':'AXPopUpButton'})[e.type]||((e.tagName==='A'||(e.tagName==='SPAN'&&!e.hasAttribute('onclick')))?'AXLink':'AXButton');
const title=(e.getAttribute('aria-label')||e.labels?.[0]?.innerText||document.getElementById(e.getAttribute('aria-labelledby'))?.innerText||e.title||e.placeholder||(e.tagName==='SELECT'?'':e.innerText)||'').trim().slice(0,60);
const active=/^[1-9]\d*$/.test(title)&&e.closest('[aria-current=page],li.active');
const expanded=e.getAttribute('aria-expanded');
const state=expanded==='true'?'expanded':expanded==='false'?'collapsed':null;
return [{x,y,w,h,role,title,value:active?'current page':state&&role==='AXButton'?state:e.tagName==='SELECT'?e.selectedOptions[0]?.text:e.type==='checkbox'||e.type==='radio'?String(e.checked):e.value,enabled:!e.disabled}]
}).slice(0,150).map((e,i)=>({...e,n:i+1}))"""


class Site:
    def __init__(self, s, read, check, result):
        self.s = s
        self.read = read
        self.result = result
        self.table = None

    def for_frame(self, *args):
        return self.table

    async def wait_for(self, seq, width, height, timeout=0.3):
        self.table = parse_table(
            {
                "table": str(seq),
                "frame_seq": seq,
                "frame": [width, height],
                "elements": await self.read(CONTROLS),
            }
        )
        self.result["tables"].append(self.table.lines())
        return self.table

    async def document_ready(self):
        # Wait for parsing and deferred scripts, without blocking on decorative
        # subresources. Some offline pages never receive the window load event.
        return await self.read("""document.readyState === 'complete' ||
            performance.getEntriesByType('navigation')[0]?.domContentLoadedEventEnd > 0""")

    async def visible_text(self):
        # Keep the verification read local. Neither the goal nor model output
        # is ever interpolated into this expression.
        return await self.read("""(()=>{
            const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
            const parts=[];
            for(let n=walker.nextNode();n&&parts.length<500;n=walker.nextNode()){
              if(!n.textContent.trim())continue;
              const range=document.createRange();range.selectNodeContents(n);
              const e=n.parentElement;
              if(!e||!e.checkVisibility({opacityProperty:true,visibilityProperty:true}))continue;
              if([...range.getClientRects()].some(r=>r.width&&r.height&&
                  e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))))
                parts.push(n.textContent.trim());
            }
            return parts.join(String.fromCharCode(10));
        })()""")

    async def element(self, el, text, fid, *, replace=False, empty_only=False):
        x, y = el["x"] + el["w"] // 2, el["y"] + el["h"] // 2
        for attempt in range(2):
            table = parse_table(
                {
                    "table": "current",
                    "frame_seq": 0,
                    "frame": [1024, 768],
                    "elements": await self.read(CONTROLS),
                }
            )
            keys = ["role", "x", "y", "w", "h", "title", "enabled"]
            if not any(
                all(el.get(k) == item.get(k) for k in keys)
                for item in table.elements.values()
            ):
                raise ValueError("stale_target")
            if text and await self.read(
                f"document.activeElement === document.elementFromPoint({x},{y})"
            ):
                return await self.enter(el, text, fid, replace, empty_only)
            tool, args = translate(["click", x, y], fid)
            # Both clients recheck the visible control and its pixel area.
            x0, y0 = max(0, el["x"]), max(0, el["y"])
            args["clicks"][0]["guard"] = {
                "x": x0,
                "y": y0,
                "width": min(el["x"] + el["w"], 1024) - x0,
                "height": min(el["y"] + el["h"], 768) - y0,
            }
            r = await self.call_tool(tool, args)
            if (
                not r.isError
                or attempt
                or json.loads(r.content[0].text)["error"] != "stale_frame"
            ):
                break
            fresh = await self.s.call_tool("observe", {})
            fid = fresh.structuredContent["frame_id"]
        # A valid focus change need not repaint the input. Never replay a
        # timed-out click. Fetch fresh pixels and verify the actual focused node.
        if (
            text
            and r.isError
            and json.loads(r.content[0].text)["error"] == "total_timeout"
        ) and await self.read(
            f"document.activeElement === document.elementFromPoint({x},{y})"
        ):
            r = await self.s.call_tool("observe", {})
        if text and not r.isError:
            r = await self.enter(el, text, r.structuredContent["frame_id"], replace, empty_only)
        return r

    async def enter(self, el, text, fid, replace, empty_only):
        x, y = el["x"] + el["w"] // 2, el["y"] + el["h"] // 2
        focus = f"document.activeElement === document.elementFromPoint({x},{y})"
        if not await self.read(focus):
            raise ValueError("focus_lost")
        if empty_only and await self.read("Boolean(document.activeElement.value)"):
            raise ValueError("field_changed")
        if replace and await self.read("Boolean(document.activeElement.value)"):
            if el["role"] not in ("AXTextField", "AXSearchField", "AXTextArea"):
                raise ValueError("invalid field")
            selected = await self.call_tool(*translate(["key", "ctrl+a"], fid))
            if selected.isError:
                return selected
            fid = selected.structuredContent["frame_id"]
            if not await self.read(focus):
                raise ValueError("focus_lost")
        return await self.call_tool(*translate(["type", text], fid))

    async def call_tool(self, tool, args):
        if tool == "act":
            args = dict(args, stable_ms=60)
        if (
            tool == "office_input"
            and args["kind"] == "type"
            and not await self.read(
                "['text','search','number','textarea'].includes(document.activeElement.type)"
            )
        ):
            raise ValueError("focus_lost")
        r = await self.s.call_tool(tool, args)
        return r


async def shell(*args):
    p = await asyncio.create_subprocess_exec(*args, stdout=asyncio.subprocess.PIPE)
    out, _ = await asyncio.wait_for(p.communicate(), 4)
    if p.returncode:
        raise RuntimeError(args)
    return out.decode().strip()


async def test(task, engine, port, folder, result):
    if "seed" in result:
        url, goal, check = result["url"], "", "false"
    else:
        url, goal, check = CASES[task]
    result.update(url=url, goal=goal)
    async with chrome(url) as (read, call):
        if task in REQUIRED:
            selectors = json.dumps(REQUIRED[task].split(","))
            ready = f"{selectors}.every(selector=>[...document.querySelectorAll(selector)].some(e=>e.offsetWidth && e.offsetHeight && e.getBoundingClientRect().top<innerHeight))"
            async with asyncio.timeout(24):
                while not await read(ready):
                    await asyncio.sleep(0.2)
            await asyncio.sleep(0.5)
        # Keep live client-side behaviour while blocking requests during interaction.
        await call("Network.enable")
        await call(
            "Network.emulateNetworkConditions",
            offline=True,
            latency=0,
            downloadThroughput=-1,
            uploadThroughput=-1,
        )
        wid = (
            await shell(
                "xdotool", "search", "--onlyvisible", "--class", "google-chrome"
            )
        ).splitlines()[-1]
        await shell("xdotool", "windowsize", "--sync", wid, "1024", "768")
        await asyncio.sleep(0.7)
        title = await shell("xdotool", "getwindowname", wid)
        result["title"] = title
        if (
            (await read("location.href")).split("#")[0] != url
            or not title
            or await read(check) is not False
        ):
            raise ValueError("invalid start")
        env = {
            k: os.environ[k] for k in ["DISPLAY", "XAUTHORITY", "DESKTOP_PILOT_XVFB"]
        }
        env["DESKTOP_PILOT_FAST_OFFICE"] = "1"
        p = StdioServerParameters(
            command=os.environ["PILOT"],
            args=["--mcp-web", wid, "--site", title],
            env=env,
        )
        # The pages load independently. Never overlap inference on BW.
        with (folder.parent / "serial.lock").open("a") as lock:
            await asyncio.to_thread(fcntl.flock, lock, fcntl.LOCK_EX)
            if task in REQUIRED and not await read(ready):
                raise ValueError("control missing after loading")
            await operate(p, read, check, result, folder, engine, goal, port, url, call)


async def operate(p, read, check, result, folder, engine, goal, port, url, call):
    async with stdio_client(p) as (r, w), ClientSession(r, w) as s:
        await s.initialize()
        site = Site(s, read, check, result)
        frame = await s.call_tool("observe", {})
        (folder / "start.png").write_bytes(base64.b64decode(frame.content[1].data))
        rec = await asyncio.create_subprocess_exec(
            "ffmpeg",
            "-loglevel",
            "error",
            "-f",
            "x11grab",
            "-video_size",
            "1024x768",
            "-framerate",
            "15",
            "-i",
            os.environ["DISPLAY"],
            "-threads",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            str(folder / "web.mp4"),
            stdin=asyncio.subprocess.PIPE,
        )
        await asyncio.sleep(0.3)
        mini = "seed" in result
        if mini:
            site.episode_done = lambda: read("WOB_DONE_GLOBAL")
            seed = result["seed"]
            await read(f"Math.seedrandom({seed});core.startEpisodeReal();true")
            goal = result["goal"] = await read("core.getUtterance()")
        else:
            finish = await start_timer(call, check)
        result["started_ns"] = time.time_ns()
        site.start = time.monotonic()
        try:
            async with asyncio.timeout(30):
                await (trial if engine == "ff" else run)(
                    site, goal, folder, result, int(port)
                )
        finally:
            result["elapsed_ms"] = round((time.monotonic() - site.start) * 1000)
            await asyncio.sleep(0.4)
            await asyncio.wait_for(rec.communicate(b"q"), 6)
            if mini:
                done, raw, reward = await read(
                    "[WOB_DONE_GLOBAL,WOB_RAW_REWARD_GLOBAL,WOB_REWARD_GLOBAL]"
                )
                result.update(
                    done=done, raw=raw, reward=reward, verified=done and raw == 1
                )
            else:
                result["samples"] = await finish()
                result["final_path"] = await read("location.origin+location.pathname")
                result["state_ok"] = await read(check) is True
                result["verified"] = (
                    result["state_ok"]
                    and result["final_path"] == url
                    and result["samples"][-1][1]
                )
            frame = await s.call_tool("observe", {})
            (folder / "final.png").write_bytes(base64.b64decode(frame.content[1].data))


if __name__ == "__main__":
    task, engine, port = sys.argv[1:]
    result = {
        "task": task,
        "engine": engine,
        "tables": [],
        "steps": [],
        "samples": [],
        "verified": False,
    }
    folder = Path(os.environ["RUN"])
    try:
        asyncio.run(test(task, engine, port, folder, result))
    except Exception as e:  # noqa: BLE001 - preserve every failed trial
        import traceback

        result["error"] = "".join(traceback.format_exception(e))
        print(result["error"])
    finally:
        (folder / "result.json").write_text(json.dumps(result, indent=2))
        print(
            task,
            engine,
            result["verified"],
            result.get("elapsed_ms"),
            result.get("status"),
        )
