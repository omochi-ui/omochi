"""Send three independently authenticated example deliveries to the local inbox."""

import hashlib
import hmac
import json
import os
from pathlib import Path
from urllib.request import Request, urlopen

here = Path(__file__).parent
base = "http://127.0.0.1:8765"


def post(path, data, headers):
    request = Request(
        base + path, data=data, headers={"Content-Type": "application/json", **headers}
    )
    with urlopen(request, timeout=5) as response:
        print(path, response.status)


if __name__ == "__main__":
    raw = (here / "github.json").read_bytes()
    signature = hmac.new(
        os.environ["GITHUB_WEBHOOK_SECRET"].encode(), raw, hashlib.sha256
    ).hexdigest()
    post(
        "/github",
        raw,
        {"X-GitHub-Event": "push", "X-Hub-Signature-256": "sha256=" + signature},
    )
    headers = {"Authorization": "Bearer " + os.environ["GRAFANA_WEBHOOK_TOKEN"]}
    notification = json.loads((here / "grafana.json").read_bytes())
    post("/grafana", json.dumps(notification).encode(), headers)
    notification["status"] = "resolved"
    for alert in notification["alerts"]:
        alert["status"] = "resolved"
    post("/grafana", json.dumps(notification).encode(), headers)
