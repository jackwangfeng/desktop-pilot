"""Seeded loopback pages. The scoring target stays outside the browser."""

import random

SHELL = """<!doctype html><title>DesktopPilot Web</title>
<style>
body{margin:0;background:#eff3f6;color:#102940;font:21px Arial}
header{background:#102940;color:white;padding:22px 68px;letter-spacing:2px}
header b{color:#6de4c6}main{margin:40px 68px}h1{font-size:36px}
section{background:white;padding:22px 26px;margin:14px 0;border-radius:12px;display:flex;align-items:center;gap:24px}
strong{flex:1}button,input{font:inherit;padding:12px 22px;border-radius:8px}
input{border:2px solid #bccdd6;caret-color:transparent}
button{color:white;background:#12665e;border:0;cursor:pointer}
button:focus,input:focus{outline:4px solid #eca52a}
button:active{background:#113755}small{color:#557282}
</style><header><b>◆ NORTH</b> &nbsp; / &nbsp; WORKSPACE</header><main id="app">
"""
JS = """</main><script>
async function finish(data){
const r=await fetch('/submit',{method:'POST',body:JSON.stringify(data)});
if(r.ok)app.innerHTML='<h1>Saved</h1><section></section>',app.querySelector('section').textContent=data.join('   /   ');
}
</script>"""


def page(task, seed):
    rng = random.Random(seed)
    if task == "shop":
        items = ["Summit", "Alpine", "Delta", "Ridge"]
        rng.shuffle(items)
        prices = rng.sample(range(24, 95), 4)
        colors = ["Blue", "Black", "Blue", "Black"]
        rng.shuffle(colors)
        color = rng.choice(colors)
        expected = [
            min(
                (prices[i], name) for i, name in enumerate(items) if colors[i] == color
            )[1]
        ]
        goal = f"Save the cheapest {color} backpack using its Save button."
        body = "<h1>Backpacks</h1>" + "".join(
            f"""<section><strong>{name}</strong><strong>{colors[i]}</strong><strong>${prices[i]}</strong><button onclick="finish(['{name}'])">Save</button></section>"""
            for i, name in enumerate(items)
        )
    elif task == "form":
        name = rng.choice(["Alex Reed", "Mia Stone", "Sam Carter"])
        code = str(rng.randint(10000, 99999))
        expected = [name, code]
        goal = f"Add a visitor named {name} with team number {code}. Save the draft."
        body = """<h1>New visitor</h1><form onsubmit="event.preventDefault();finish([visitor.value,teamnumber.value])">
        <section><strong>Full name</strong><input id=visitor required></section>
        <section><strong>Team number</strong><input id=teamnumber required></section>
        <button>Save draft</button></form>"""
    elif task == "book":
        days = ["Monday", "Tuesday", "Friday"]
        slots = ["10:30", "14:00", "16:30"]
        rng.shuffle(days)
        rng.shuffle(slots)
        expected = [rng.choice(days), rng.choice(slots)]
        goal = f"Reserve the meeting room for {expected[0]} at {expected[1]}. Choose the day then click the time to reserve."
        body = (
            "<h1>Meeting room</h1><p>Choose a day</p><section>"
            + "".join(f"""<button onclick="pick('{d}')">{d}</button>""" for d in days)
            + "</section>"
        )
        body += (
            '<template id="times"><section>'
            + "".join(
                f"""<button onclick="finish([day,'{t}'])">{t}</button>""" for t in slots
            )
            + """</section></template>
        <script>let day;function pick(d){day=d;app.innerHTML='<h1>'+d+'</h1><p>Choose a time to reserve</p>'+times.innerHTML}</script>"""
        )
    else:
        raise ValueError(task)
    return goal, expected, (SHELL + body + JS).encode()
