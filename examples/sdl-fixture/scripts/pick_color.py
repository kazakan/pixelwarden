"""Example script step: decides the packet payload and hands it back as a variable.

VRT passes context as environment variables (VRT_RUN_ID, VRT_CASE_ID,
VRT_PID, VRT_WINDOW, VRT_ARTIFACT_DIR, VRT_PROJECT_DIR). A JSON object on
the last stdout line becomes variables for later steps.
"""
import json
import os
import sys

print("case:", sys.argv[1] if len(sys.argv) > 1 else "?", "pid:", os.environ.get("VRT_PID"))
print(json.dumps({"color": "c8"}))
