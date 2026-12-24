"""Opt-in GPT-Live WebRTC check. No microphone, desktop, audio playback or tools.

Run from the repository root with Chrome and websocket-client installed:
python3 scripts/vision/gpt_live_probe.py [--connect [--red-only] [--prompt]]
Without --connect only check the project's model list. One billed session per connect.
"""

import json

if __package__:
    from .openai_live import MODEL, OFFER, api, probe_browser
else:
    from openai_live import MODEL, OFFER, api, probe_browser

CHECK = """async ({sdp, control, prompt, onset}) => {
    const wait = ms => new Promise(r=>setTimeout(r,ms));
    const report = {events:seen, frames:0, bytes:0};
    let track;
    try {
        await pc.setRemoteDescription({type:"answer",sdp});
        for (let i=0;i<120 && !seen["session.started"] && !seen.error;i++) await wait(100);
        report.connection=pc.connectionState;
        report.ice=pc.iceConnectionState;
        report.direction=video.currentDirection;
        if (seen["session.started"] && video.currentDirection==="sendonly"){
            const canvas=document.createElement('canvas');
            canvas.width=640; canvas.height=360;
            const g=canvas.getContext("2d");
            track=canvas.captureStream(8).getVideoTracks()[0];
            await video.sender.replaceTrack(track);
            for(let i=0;i<104;i++){
                window.frameIndex=i;
                g.fillStyle=control||i<onset?"#ba2424":"#138c43";
                g.fillRect(0,0,640,360);
                g.fillStyle="white"; g.font="bold 54px sans-serif";
                g.fillText("Pilot "+i,185,195);
                if(prompt && (i===40)){
                    channel.send(JSON.stringify({type:"session.instructions.append",
                        event_id:"visual_"+i,delegation_id:null,
                        content:"Green screen? Delegate now if green. Stay silent."}));
                }
                await wait(125);
            }
            for(const x of (await silentSender.getStats()).values()) {
                if(x.type==="outbound-rtp" && x.kind==="audio") report.silentPackets=x.packetsSent;
            }
            for(const x of (await video.sender.getStats()).values()) {
                if(x.type==="outbound-rtp" && x.kind==="video"){
                    report.frames+=x.framesEncoded||0; report.bytes+=x.bytesSent||0;
                }
                if(x.type==="remote-inbound-rtp" && x.kind==="video") report.receiverReport=true;
            }
        }
    } finally {
        if(channel.readyState==="open"){
            channel.send(JSON.stringify({type:"session.close"}));
            for(let i=0;i<40 && !seen["session.closed"];i++) await wait(100);
        }
        track?.stop(); pc.close(); await ctx.close();
    }
    report.delegatedAt=window.delegations;
    report.errors=window.errors;
    report.prompt=prompt;
    report.triggerMatched=control ? !report.delegatedAt.length :
        report.delegatedAt.length===1 && report.delegatedAt[0]>=onset;
    report.greenAt=control?null:onset;
    return report;
}"""


def run():
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--connect", action="store_true", help="start one billed synthetic session"
    )
    parser.add_argument("--red-only", action="store_true")
    parser.add_argument(
        "--prompt", action="store_true", help="remind the model at frame 40"
    )
    parser.add_argument(
        "--onset", type=int, choices=range(8, 65), default=24, metavar="8..64"
    )
    args = parser.parse_args()
    if not any(m["id"] == MODEL for m in api("models")["data"]):
        raise SystemExit("Model not listed")
    print(MODEL, "listed", flush=True)
    if not args.connect:
        return
    with probe_browser() as evaluate:
        offer = evaluate(OFFER)
        if "H264/90000" not in offer:
            raise SystemExit("No H264 in offer")
        result = api(
            "live/sessions",
            {
                "session": {
                    "model": MODEL,
                    "delegation": {"type": "client"},
                    "input": [
                        {
                            "type": "message",
                            "role": "user",
                            "content": [
                                {
                                    "type": "input_text",
                                    "text": "Watch the video now. When you see a green background, immediately delegate to the backend. Do nothing while red. No speech.",
                                }
                            ],
                        }
                    ],
                    "instructions": "Stay silent. Only when the screen turns green, delegate to the client once. Never speak.",
                },
                "transport": {"type": "webrtc", "sdp": offer},
            },
        )
        report = evaluate(
            CHECK,
            {
                "sdp": result["transport"]["sdp"],
                "control": args.red_only,
                "prompt": args.prompt,
                "onset": args.onset,
            },
        )
        print(json.dumps(report))
        if not (
            report["events"].get("session.started")
            and report["frames"]
            and report["bytes"]
            and report["events"].get("session.closed")
            and report.get("silentPackets")
            and report.get("receiverReport")
            and (
                not args.prompt or report["events"].get("session.instructions.appended")
            )
            and not report["events"].get("error")
        ):
            raise SystemExit("Transport, prompt or graceful close unconfirmed")
        if not report["triggerMatched"]:
            raise SystemExit("Delegation did not match visual condition")


if __name__ == "__main__":
    run()
