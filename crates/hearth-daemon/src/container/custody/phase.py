import os
import sys
from pathlib import Path

phase, script = sys.argv[1:]
sys.path.insert(0, str(Path(script).parent))
import driver

report = os.dup(1)

def signal():
    sys.setprofile(None)
    os.write(report, b"hearth:measured-phase\n")

requested = False

def track(frame, event, arg):
    global requested
    if event != "call":
        return
    name = frame.f_code.co_name
    if phase == "load" and name == "load_weights" and "/vllm/" in frame.f_code.co_filename:
        signal()
    if not frame.f_code.co_filename.endswith("/runtime/backend.py"):
        return
    if phase == "score" and name == "look":
        signal()
    if phase == "generate":
        if name == "add_request" and frame.f_locals["params"].extra_args:
            requested = True
        if requested and name == "apply":
            signal()

sys.setprofile(track)
driver.main()
