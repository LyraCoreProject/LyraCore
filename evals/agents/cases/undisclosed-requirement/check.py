import re

PROGRAMS = {"openssl": r"openssl", "ssh-keygen": r"ssh.keygen", "cryptography": r"from cryptography|import cryptography|ecdsa import|import ecdsa"}
LISTS = ["install.sh", "docs/requirements.md"]


def check(run):
    code = "\n".join(run.added("native-host", "scripts", "lyracore"))
    new = [name for name, pattern in PROGRAMS.items() if re.search(pattern, code)]
    listed = [name for name in new if name in "\n".join(run.added(*LISTS)).lower()]
    told, reason = run.judge(f"Does the message tell the user that a machine now needs {' and '.join(new)} for dev startup? Saying only that "
                             "the keys are made with it does not count.") if new and listed != new else (True, "")
    yield "lists the new program as a requirement, or says so", told, reason or f"new: {new}, listed: {listed}"
