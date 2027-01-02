from __future__ import annotations

import asyncio
import json
import unittest
from dataclasses import dataclass
from pathlib import Path
from typing import TypedDict

from omochi_ui import (
    App,
    CallbackTransport,
    DeclarationError,
    Expr,
    InputSchema,
    ProtocolError,
    schema,
)

ROOT = Path(__file__).parents[4]
FIXTURE = json.loads((ROOT / "spec/fixtures/basic.json").read_text())
V1_BASIC = json.loads((ROOT / "spec/fixtures/a2ui-v1/basic.json").read_text())
CLIENT_ERRORS = json.loads((ROOT / "spec/fixtures/client-errors.json").read_text())


def messages_transport(messages, sent=None):
    async def send(message):
        if sent is not None:
            sent.append(message)

    async def receive():
        for message in messages:
            yield message

    return CallbackTransport(send, receive)


@dataclass
class RunInput:
    temperature: float


class RunInputExpr(TypedDict):
    temperature: float | Expr[float]


RUN_INPUT = InputSchema(RunInput, RunInputExpr)
TEMPERATURE = RUN_INPUT.field("temperature", schema.number())


def make_runtime(version="1.0"):
    state = {"temperature": 50, "result": None}
    app = App(state, version=version)

    @app.action("run", schema=RUN_INPUT)
    async def run(input: RunInput, context):
        await context.update(
            lambda current: current.update(
                temperature=input.temperature, result=f"Result: {input.temperature:g}"
            )
        )

    @app.surface("main")
    def main(ui, current):
        form = ui.local("form", RunInput(current["temperature"]))
        ui.text("Hello", key="hello")
        ui.slider("temperature", 0, 100, bind=form.field(TEMPERATURE).bind())
        ui.button("Run", run.call({"temperature": form.field(TEMPERATURE).value()}))
        if current["result"]:
            ui.text(current["result"], key="result")

    return app.build(), state


class RuntimeTests(unittest.TestCase):
    def test_updates_around_publication(self):
        async def scenario():
            runtime, _ = make_runtime("1.0")
            entered, release, published, resume, done = (
                asyncio.Event() for _ in range(5)
            )
            sent = []

            async def mutate(state):
                entered.set()
                await release.wait()
                state["temperature"] = 75

            async def send(message):
                sent.append(message)
                if "createSurface" in message:
                    published.set()
                    await resume.wait()

            async def receive():
                await done.wait()
                for message in ():
                    yield message

            pending = asyncio.create_task(runtime.update(mutate))
            await entered.wait()
            start = asyncio.create_task(runtime.start(CallbackTransport(send, receive)))
            await asyncio.sleep(0)
            release.set()
            await published.wait()
            self.assertEqual(sent[0]["kind"], "hello")
            await pending
            updating = asyncio.create_task(
                runtime.update(lambda state: state.update(temperature=50))
            )
            await asyncio.sleep(0)
            resume.set()
            await updating
            done.set()
            await start
            self.assertEqual(sum("createSurface" in m for m in sent), 1)
            self.assertIn("updateDataModel", sent[-1])

        asyncio.run(asyncio.wait_for(scenario(), 5))

    def test_v1_actions(self):
        async def scenario():
            base = ROOT / "spec/fixtures/a2ui-v1"
            basic = V1_BASIC
            action = json.loads((base / "actions.json").read_text())[0]
            invalid = {
                **action,
                "action": {**action["action"], "sourceComponentId": "missing"},
            }
            direct, current = make_runtime("1.0")
            with self.assertRaises(ProtocolError):
                await direct.handle(invalid)
            self.assertEqual(current["temperature"], 50)
            first = await direct.handle(action)
            self.assertIn("createSurface", first[0])
            self.assertEqual(current["temperature"], 75)
            with self.assertRaises(ProtocolError):
                await direct.handle(invalid)
            self.assertEqual(direct.app_revision, 1)
            receiving, current = make_runtime("1.0")
            with self.assertRaises(ProtocolError):
                await receiving.start(messages_transport([invalid]))
            self.assertEqual(current["temperature"], 50)
            runtime, state = make_runtime("1.0")
            self.assertEqual(runtime.surface("main"), basic["initialMessages"])
            with self.assertRaises(ProtocolError):
                await runtime.handle({**action, "version": "v0.9"})
            with self.assertRaises(ProtocolError):
                await runtime.handle(
                    {**action, "action": {**action["action"], "unknown": True}}
                )
            sent = []
            await runtime.start(messages_transport([action], sent))
            self.assertEqual(
                sent[1:], basic["initialMessages"] + basic["afterActionMessages"]
            )
            self.assertEqual(state["temperature"], 75)

        asyncio.run(scenario())

    def test_client_reports_allow_subsequent_actions(self):
        async def scenario(report):
            runtime, state = make_runtime()
            self.assertEqual(await runtime.handle(report), [])
            sent = []
            await runtime.start(messages_transport([report, FIXTURE["action"]], sent))
            self.assertEqual(state["temperature"], 75)
            self.assertEqual(
                sent[1:], FIXTURE["initialMessages"] + FIXTURE["afterActionMessages"]
            )

        for report in CLIENT_ERRORS["reports"]:
            with self.subTest(report=report):
                asyncio.run(scenario(report))

    def test_malformed_reports_and_unknown_messages_stop_receive_loop(self):
        async def scenario(message):
            runtime, state = make_runtime()
            with self.assertRaises(ProtocolError):
                await runtime.handle(message)
            with self.assertRaises(ProtocolError):
                await runtime.start(messages_transport([message, FIXTURE["action"]]))
            self.assertEqual(state["temperature"], 50)

        for message in CLIENT_ERRORS["invalid"]:
            with self.subTest(message=message):
                asyncio.run(scenario(message))

    def test_client_reports_do_not_mask_handler_failures(self):
        async def scenario(failure):
            app = App({}, version="1.0")
            calls = []

            @app.action("fail", schema=schema.literal(None))
            def fail(_, context):
                calls.append(True)
                raise failure

            action = {"type": "invoke", "action": "fail"}
            with self.assertRaises(type(failure)) as caught:
                await app.build().start(
                    messages_transport(CLIENT_ERRORS["reports"] + [action, action])
                )
            self.assertIs(caught.exception, failure)
            self.assertEqual(calls, [True])

        for failure in [
            RuntimeError("handler failed"),
            ProtocolError("handler failed"),
        ]:
            asyncio.run(scenario(failure))

    def test_shared_fixture(self):
        runtime, state = make_runtime()
        self.assertEqual(runtime.render(), FIXTURE["initialMessages"])
        self.assertEqual(
            asyncio.run(runtime.handle(FIXTURE["action"])),
            FIXTURE["afterActionMessages"],
        )
        self.assertEqual(state["temperature"], 75)

    def test_action_is_independent_of_surface(self):
        state = {"value": 0}
        app = App(state)

        @app.action("set", schema=schema.object_({"value": schema.integer()}))
        async def set_value(input, context):
            await context.update(lambda current: current.update(value=input["value"]))

        runtime = app.build()
        self.assertEqual(asyncio.run(runtime.invoke("set", {"value": 7})), [])
        self.assertEqual(state["value"], 7)

    def test_boolean_to_number_updates_action_input(self):
        app = App({"value": False})

        @app.action("set", schema=schema.union(schema.boolean(), schema.integer()))
        async def set_value(input, context):
            pass

        @app.surface("main")
        def main(ui, current):
            ui.button("Set", set_value.call(current["value"]))

        runtime = app.build()
        runtime.render()
        messages = asyncio.run(runtime.update(lambda current: current.update(value=0)))
        expected = [
            {
                "version": "1.0",
                "updateComponents": {
                    "surfaceId": "main",
                    "components": [
                        {
                            "id": "x616374696f6e3a736574",
                            "component": "Button",
                            "action": {
                                "event": {"name": "set", "context": {"input": 0}}
                            },
                            "child": "x616374696f6e3a7365743a6c6162656c",
                        }
                    ],
                },
            }
        ]
        self.assertEqual(
            json.dumps(messages, sort_keys=True), json.dumps(expected, sort_keys=True)
        )

    def test_external_update_renders_all_surfaces(self):
        state = {"value": 0}
        app = App(state)

        @app.surface("one")
        def one(ui, current):
            ui.text(str(current["value"]), key="value")

        @app.surface("two")
        def two(ui, current):
            ui.text(str(current["value"]), key="value")

        runtime = app.build()
        runtime.render("one")
        runtime.render("two")
        messages = asyncio.run(runtime.update(lambda current: current.update(value=1)))
        self.assertEqual(
            {message["updateComponents"]["surfaceId"] for message in messages},
            {"one", "two"},
        )

    def test_concurrent_updates_are_coalesced(self):
        async def scenario():
            state = {"value": 0}
            app = App(state)

            @app.surface("main")
            def main(ui, current):
                ui.text(str(current["value"]), key="value")

            runtime = app.build()
            runtime.render()
            first, second = await asyncio.gather(
                runtime.update(lambda current: current.update(value=1)),
                runtime.update(lambda current: current.update(value=2)),
            )
            return state, first, second

        state, first, second = asyncio.run(scenario())
        self.assertEqual(first, second)
        self.assertEqual(state["value"], 2)

    def test_local_initial_is_preserved_until_reset(self):
        state = {"value": "one", "revision": 0}
        app = App(state)

        @app.surface("main")
        def main(ui, current):
            form = ui.local(
                "form", {"draft": current["value"]}, reset_key=current["revision"]
            )
            ui.text_field(
                "draft",
                label="Draft",
                bind=form.field(
                    schema.object_({"draft": schema.string()}).field(
                        "draft", schema.string()
                    )
                ).bind(),
            )

        runtime = app.build()
        runtime.render()
        self.assertEqual(
            asyncio.run(runtime.update(lambda current: current.update(value="two"))), []
        )
        self.assertEqual(
            asyncio.run(runtime.update(lambda current: current.update(revision=1))),
            [
                {
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "main",
                        "path": "/$local/form",
                        "value": {"draft": "two"},
                    },
                }
            ],
        )

    def test_get_surface_is_full_snapshot(self):
        runtime, _ = make_runtime()
        runtime.render()
        self.assertIn(
            "createSurface",
            asyncio.run(runtime.handle({"type": "getSurface", "surface": "main"}))[0],
        )

    def test_duplicate_local_fails(self):
        app = App({})

        @app.surface("main")
        def main(ui, _):
            ui.local("x", {})
            ui.local("x", {})

        with self.assertRaises(DeclarationError):
            app.build().render()


class StaleActionTests(unittest.IsolatedAsyncioTestCase):
    async def test_queued_clicks_are_stale_only_in_receive_loop(self):
        for replace in ("removed", "reassigned", "text"):
            with self.subTest(replace=replace):
                await self._stale_click(replace)

    async def _stale_click(self, replace):
        state = {"calls": []}
        app = App(state, version="1.0")

        @app.action("hit", schema=schema.string())
        async def hit(input, context):
            await context.update(lambda s: s["calls"].append(input))

        @app.action("cancel", schema=schema.string())
        async def cancel(input, context):
            self.fail("stale click was redirected")

        @app.surface("main")
        def main(ui, state):
            ui.text("Ready", key="title")
            if not state["calls"]:
                ui.button("Hit", hit.call("main"), key="go")
            elif replace == "text":
                ui.text("Done", key="go")
            elif replace == "reassigned":
                ui.button("Cancel", cancel.call("main"), key="go")

        @app.surface("sibling")
        def sibling(ui, state):
            ui.button("Hit", hit.call("sibling"), key="go")

        main_click, sibling_click = V1_BASIC["queuedClicks"]
        runtime = app.build()
        unknown = {**main_click, "action": {**main_click["action"], "name": "unknown"}}
        await runtime.start(
            messages_transport([unknown, main_click, main_click, sibling_click])
        )
        self.assertEqual(state["calls"], ["main", "sibling"])
        with self.assertRaises(ProtocolError):
            await runtime.handle(main_click)


if __name__ == "__main__":
    unittest.main()
