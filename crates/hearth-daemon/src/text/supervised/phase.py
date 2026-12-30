import os
from pathlib import Path
import sys
import time

phase, mode, script = sys.argv[1:]
sys.path.insert(0, str(Path(script).parent))
import driver

def mark(frame, event, arg):
    data = frame.f_locals
    if event == "line" and (
        (phase == "load" and data.get("weights")) or
        (phase == "generate" and "response" in data) or
        (phase == "score" and "places" in data)
    ):
        sys.settrace(None)
        os.write(2, b"\nhearth:measured-phase\n")
        if mode == "pause":
            time.sleep(60)
        return None
    return mark

def track(frame, event, arg):
    if event == "call" and frame.f_code.co_name == method and frame.f_code.co_filename.endswith(source):
        return mark
    return None

method, source = {
    "load": ("load_model", "/mlx_lm/utils.py"),
    "generate": ("write", "/backend.py"),
    "score": ("compare", "/backend.py"),
}[phase]

sys.settrace(track)
driver.main()
