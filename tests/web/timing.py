"""Observe page state independently in a separate JS world with no input access."""


async def start_timer(call, check):
    tree = await call("Page.getFrameTree")
    context = await call(
        "Page.createIsolatedWorld",
        frameId=tree["frameTree"]["frame"]["id"],
        worldName="pilot-score",
    )

    async def evaluate(expression):
        reply = await call(
            "Runtime.evaluate",
            expression=expression,
            contextId=context["executionContextId"],
            returnByValue=True,
        )
        if "exceptionDetails" in reply:
            raise ValueError("invalid scoring expression")
        return reply["result"].get("value")

    # Record transitions only, including any regression after apparent success.
    initial = await evaluate(
        """(()=>{
    const t0=performance.now(), changes=[];
    let last;
    const poll=()=>{
        const ok=Boolean(CHECK);
        if(last!==ok){last=ok;changes.push([Math.round(performance.now()-t0),ok]);}
    };
    poll();
    const timer=setInterval(poll,16);
    globalThis.finishScore=()=>{clearInterval(timer);poll();return changes};
    return last;
    })()""".replace("CHECK", check)
    )
    if initial is not False:
        raise ValueError("already complete")

    async def finish():
        return await evaluate("finishScore()")

    return finish
