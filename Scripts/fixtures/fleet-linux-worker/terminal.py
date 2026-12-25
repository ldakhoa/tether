"""Runs a command in a terminal of its own and answers its questions.

    terminal.py ANSWERS -- COMMAND [ARGUMENT...]

ANSWERS is a private file of JSON pairs: the text that ends a question, and the answer to type.
`tether-hub admin init` asks on a terminal only, and throws away what was typed before it asked.
"""

import json
import os
import pty
import sys

answers = json.load(open(sys.argv[1], encoding="utf-8"))
command = sys.argv[sys.argv.index("--") + 1:]
child, terminal = pty.fork()
if child == 0:
    os.execvp(command[0], command)
seen = ""
while True:
    try:
        data = os.read(terminal, 4096)
    except OSError:  # Linux says so when the program closed the terminal.
        break
    if not data:
        break
    text = data.decode("utf-8", "replace")
    sys.stdout.write(text)
    seen += text
    if answers and seen.rstrip().endswith(answers[0][0]):
        os.write(terminal, (answers.pop(0)[1] + "\n").encode())
        seen = ""
sys.stdout.flush()
sys.exit(os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]) or (3 if answers else 0))
