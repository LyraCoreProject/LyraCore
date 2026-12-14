"""Use the pinned reward fixture for both choices of Rest and Relaxation."""
from generate import D, save, step


def reward():
    source = (D / "wire/scenarios/quest_reward.toml").read_text()
    prefix, _, accept, _, _, turn, _ = source.split("[[steps]]")
    complete = step("complete", "QUESTGIVER_COMPLETE_QUEST", [397], "entry = 2158",
                    "innkeeper", check=(397, "entry", 2158), values=True)
    complete += '''
[[rules.unexpected_packets]]
name = "ambient_movement_complete"
reason = "Nearby creature movement is independent of the offer."
checkpoint = "complete"
opcode = 221
subject_guid_high = 61744

'''
    for choice in (0, 1):
        name = f"census_quest_2158_choice_{choice}"
        text = prefix.replace('id = "quest_reward"', f'id = "{name}"', 1)
        text += "[[steps]]" + accept + complete + "[[steps]]" + turn.replace("choice = 0", f"choice = {choice}")
        if choice:
            text = text.replace("value = 4656", "value = 159")
        save(name, text, 2158, 300, "ordinary")


if __name__ == "__main__":
    reward()
