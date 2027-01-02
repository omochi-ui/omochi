from dataclasses import dataclass, field
from typing import TypedDict, assert_type

from omochi_ui import UI, Action, ActionContext, App, Expr, InputSchema, schema
from omochi_ui.catalog import V1CheckRule, ValidationResult


@dataclass
class State:
    temperature: float = 50


@dataclass
class RunInput:
    temperature: float


class RunExpr(TypedDict):
    temperature: float | Expr[float]


class Status(TypedDict):
    valid: bool
    message: str


class CodedStatus(Status):
    code: str


inputs = InputSchema(RunInput, RunExpr)
temperature = inputs.field("temperature", schema.number())
app: App[State, UI] = App(State())


@app.action(schema=inputs)
async def run(value: RunInput, ctx: ActionContext[State]) -> None:
    async with ctx.update() as state:
        assert_type(state, State)
        state.temperature = value.temperature


assert_type(run, Action[RunInput, RunExpr])


@app.surface("main")
def view(ui: UI, state: State) -> None:
    form = ui.local("form", RunInput(state.temperature))
    ui.slider("temperature", 0, 100, bind=form.field(temperature).bind())
    ui.button("Run", run.call({"temperature": form.field(temperature).value()}))
    ok = ui.local("ok", True)
    ui.text("Hello", accessibility={"hidden": ok.bind()})
    ui.text("Hi", accessibility={"hidden": ok.value()})
    ui.component("Video", key="video", url="clip.mp4")
    ui.component("AudioPlayer", key="audio", url="song.mp3", description="Song")
    initial: Status = {"valid": False, "message": "Invalid"}
    status = ui.local("status", initial)
    coded: CodedStatus = {"valid": False, "message": "Invalid", "code": "INVALID"}
    coded_status = ui.local("coded", coded)
    result: ValidationResult = {"valid": True}
    validation = ui.local("validation", result)
    merge_rule: V1CheckRule = {
        "condition": {
            "call": "omochiMergeObjects",
            "args": {"objects": [{"valid": True}]},
            "returnType": "object",
        }
    }
    ui.text_field(
        "name",
        label="Name",
        checks=[
            merge_rule,
            {"condition": ok.bind(), "message": "Invalid"},
            {"condition": ok.value()},
            {"condition": status.bind()},
            {"condition": coded_status.bind()},
            {"condition": validation.bind()},
            {
                "condition": {
                    "call": "required",
                    "args": {"value": {"path": "/inputs/name"}},
                },
                "message": "Required",
            },
        ],
    )


from omochi_ui import merge_objects


@app.action(schema=schema.string())
def name_action(value: str, ctx: ActionContext[State]) -> None:
    pass


name_action.call(Expr[str]("/$local/name"))
run.call(
    merge_objects(
        schema.from_type(RunInput),
        schema.from_type(RunInput).input(Expr[RunInput]("/$local/form")),
    )
)


@dataclass
class Note:
    text: str | None
    normalized: str = field(init=False)

    def __post_init__(self) -> None:
        self.normalized = (self.text or "").lower()


class NoteExpr(TypedDict):
    text: str | None | Expr[str]


@app.action(schema=InputSchema(Note, NoteExpr))
def save_note(value: Note, ctx: ActionContext[State]) -> None:
    pass


save_note.call({"text": Expr[str]("/$local/name")})
save_note.call(Note("Hello"))
