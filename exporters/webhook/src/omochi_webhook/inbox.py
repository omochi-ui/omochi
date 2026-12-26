import re
from collections import deque
from dataclasses import dataclass, field
from datetime import UTC, datetime
from urllib.parse import quote, urlsplit

from omochi_ui import App, ui

HISTORY_LIMIT = 100


@dataclass(frozen=True)
class Notification:
    source: str
    headline: str
    summary: str
    details: tuple[str, ...]
    compare_url: str | None = None


@dataclass(frozen=True)
class Receipt:
    number: int
    at: str
    notification: Notification


@dataclass
class Inbox:
    history: deque[Receipt] = field(default_factory=lambda: deque(maxlen=HISTORY_LIMIT))
    selected: int | None = None
    sequence: int = 0

    def add(self, notification: Notification, at: str | None = None) -> None:
        self.sequence += 1
        self.history.appendleft(
            Receipt(
                self.sequence,
                at or datetime.now(UTC).isoformat(timespec="seconds"),
                notification,
            )
        )


def string(value: object, limit: int = 4096) -> str:
    if not isinstance(value, str) or not value or len(value) > limit:
        raise ValueError("missing or oversized text")
    # Reject unpaired surrogates before they enter retained UI state.
    value.encode("utf-8")
    return value


def objects(value: object, limit: int):
    if not isinstance(value, list) or len(value) > limit:
        raise ValueError("invalid collection")
    for item in value:
        if not isinstance(item, dict):
            raise TypeError("expected object")
        yield item


def github_push(data: dict) -> Notification:
    repository = string(data["repository"]["full_name"], 256)
    ref = string(data["ref"], 256)
    commits = list(objects(data["commits"], 100))
    details = []
    for commit in commits:
        short_id = string(commit["id"], 128)[:12]
        message = commit["message"]
        if message == "":
            details.append(short_id)
        else:
            subject = string(message).splitlines()[0]
            details.append(f"{short_id} {subject}".rstrip())
    compare = data.get("compare")
    if compare:
        link = urlsplit(string(compare))
        if (
            link.scheme != "https"
            or not link.hostname
            or link.username
            or link.password
        ):
            raise ValueError("invalid compare URL")
    return Notification(
        "GitHub",
        f"{repository} · {ref}",
        f"{len(commits)} commit" if len(commits) == 1 else f"{len(commits)} commits",
        tuple(details),
        compare or None,
    )


def grafana_alert(data: dict) -> Notification:
    def status(value):
        if value not in ("firing", "resolved"):
            raise ValueError("invalid status")
        return value

    state = status(data["status"])
    alerts = list(objects(data["alerts"], 100))
    if not alerts:
        raise ValueError("no alerts")
    details = []
    for index, alert in enumerate(alerts, 1):
        labels = alert["labels"]
        annotations = alert.get("annotations", {})
        if (
            not isinstance(labels, dict)
            or len(labels) > 64
            or not isinstance(annotations, dict)
        ):
            raise ValueError("invalid alert metadata")
        details.append(f"Alert {index} · {status(alert['status'])}")
        details += [f"{string(k)} = {string(v)}" for k, v in sorted(labels.items())]
        for key in ("summary", "description"):
            if annotations.get(key):
                details.append(string(annotations[key]))
    title = string(data.get("title") or data.get("receiver") or "Alerting", 256)
    return Notification(
        "Grafana", f"{state} · {title}", f"{len(alerts)} alerts", tuple(details)
    )


def plain(text: str) -> str:
    # Body Text supports Markdown. Only escape punctuation that can change the
    # display, so ordinary timestamps, refs and names also read well as raw text.
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    text = re.sub(r"([\\`*_{}\[\]()<>#!|~]|&(?=[\w#]+;))", r"\\\1", text)
    text = re.sub(r"(?m)^([ ]{0,3})([-+=])", r"\1\\\2", text)
    text = re.sub(r"(?m)^([ ]{0,3}\d{1,9})\.(?=\s|$)", r"\1\\.", text)
    # Leading indentation can turn escaped characters back into verbatim code.
    return re.sub(
        r"(?m)^(?= {4}| {0,3}\t)[ \t]",
        lambda match: f"&#{ord(match[0])};",
        text,
    )


def build_inbox():
    app = App(Inbox())

    @app.action
    async def select(number: int, context):
        async with context.update() as inbox:
            if any(item.number == number for item in inbox.history):
                inbox.selected = number

    def view(inbox):
        ui.text("Received notifications", key="title", variant="h2")
        for item in inbox.history:
            note = item.notification
            ui.button(
                plain(f"{note.source} · {item.at} · {note.headline} · {note.summary}"),
                # Update an existing slot when its receipt ages out of replay.
                key=f"receipt-{item.number % HISTORY_LIMIT}",
                on_click=select,
                input=item.number,
            )
        chosen = next(
            (item for item in inbox.history if item.number == inbox.selected), None
        )
        if chosen:
            note = chosen.notification
            lines = [
                plain(note.headline),
                f"{note.source} · {chosen.at} · {note.summary}",
            ]
            lines.extend(plain(line) for line in note.details)
            if note.compare_url:
                target = quote(note.compare_url, safe=":/?&=%+#@")
                lines.append(f"[Compare changes]({target})")
            detail = "\n\n".join(lines)
        else:
            detail = (
                "Select a receipt to view its details"
                if inbox.history
                else "Waiting for notifications"
            )
        ui.text(detail, key="detail", metadata={"extensions": {"omochiMarkdown": True}})

    app.mount(view)
    return app.build()
