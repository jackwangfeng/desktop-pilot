"""Fresh background tasks. Both agents get all button names and the required order."""

import json
import random


def draw():
    rng = random.SystemRandom()
    specs = [
        ("simple", ["Notebook"], ["Locate"]),
        ("medium", ["Vendor", "Warehouse"], ["Validate"]),
        (
            "complex",
            ["Venue", "Host", "Sponsor"],
            ["Start", "Details", "Summary", "Done"],
        ),
        ("complex", ["Label", "Group"], ["Continue", "Confirm", "Finish"]),
    ]
    cases = []
    allowed = {
        "set_text": sorted({"Note"} | {n for _, fields, _ in specs for n in fields}),
        "invoke": sorted({"Reset"} | {a for _, _, actions in specs for a in actions}),
    }
    for i, (tier, names, actions) in enumerate(specs):
        values = dict(
            zip(
                names,
                rng.sample(
                    [
                        "Falcon",
                        "Hazel",
                        "Ruby",
                        "Walnut",
                        "Elm",
                        "Amber",
                        "Aspen",
                        "Dahlia",
                        "Comet",
                        "Lilac",
                        "Fox",
                    ],
                    len(names),
                ),
            )
        )
        fields = names + ([] if len(names) == 3 else ["Note"])
        rng.shuffle(fields)
        rng.shuffle(names)
        inputs = ", ".join(f"{name} = {values[name]}" for name in names)
        steps = " then ".join(f"press {a}" for a in actions)
        goal = f"Only in FixtureApp, fill {inputs}. Leave other fields blank. In order, {steps}. Each button reveals the next. Do not stop until Completed is shown. Never use Reset."
        cases.append(
            {
                "tier": tier,
                "fields": fields,
                "values": values,
                "actions": actions,
                "goal": goal,
                "shift": i % 2,
                "first": "dp" if i % 2 else "ff",
            }
        )
    return {"allow": allowed, "cases": cases}


if __name__ == "__main__":
    print(json.dumps(draw(), indent=2))
