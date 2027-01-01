from omochi_ui import UI, ActionContext, Expr, schema
from positive import State, app, run, temperature

run.call({})  # error: missing temperature
run.call({"temperature": "wrong"})  # error: wrong value type


def view(ui: UI, state: State) -> None:
    local = ui.local("name", "text")
    ui.text("Hello", accessibility={"hidden": local.value()})  # error: needs a boolean
    ui.component(
        "Video", key="video", url="clip.mp4", description="Clip"
    )  # error: only AudioPlayer accepts a media description
    ui.text_field(
        "name", label="Name", checks=[{"condition": local.bind()}]
    )  # error: a string is not a validation result
    ui.slider("temperature", 0, 100, bind=local.bind())  # error: wrong binding
    _expr: Expr[float] = local.value()  # error: wrong expression
    local.field(temperature)  # error: wrong field owner


@app.action(schema=schema.string())
def handler(value: int, ctx: ActionContext[State]) -> None:  # error: wrong input
    pass


from omochi_ui import merge_objects
from positive import name_action

name_action.call(Expr[int]("/$local/count"))  # error: wrong whole-value expression
run.call(
    merge_objects(
        schema.map_(schema.string()),
        schema.map_(schema.string()).input({"temperature": "wrong"}),
    )
)  # error: wrong merged input

from omochi_ui.catalog import Accessibility, TextFieldProps, V1CheckRule

bad_label: Accessibility = {"label": False}  # error: expected dynamic string
missing_value: TextFieldProps = {"label": "A"}  # error: required value
bad_check: V1CheckRule = {
    "condition": {"call": "validate", "args": {}, "returnType": "void"}
}  # error: void condition
