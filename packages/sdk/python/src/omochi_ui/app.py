from __future__ import annotations

import asyncio
import inspect
from collections.abc import Callable, Coroutine
from contextlib import AbstractAsyncContextManager, asynccontextmanager, suppress
from dataclasses import dataclass, field
from typing import (
    Any,
    Generic,
    TypeVar,
    cast,
    get_type_hints,
    overload,
)

from typing_extensions import TypeVar as DefaultTypeVar

from ._context import current_ui
from .builder import UI
from .catalog import BASIC_CATALOG, Catalog
from .errors import DeclarationError, ProtocolError
from .expression import Expr, encode_input, references
from .inputs import compose
from .ir import validate_declaration_surface_id
from .reconcile import Reconciler
from .references import compatible_type
from .resources import ResourceRegistry, hello
from .schema import InputSchema, Schema, from_type
from .transport import StdioTransport, Transport
from .v1 import BASIC_V1, validate_client
from .wire import WireVersion

InputType = TypeVar("InputType")
StateType = TypeVar("StateType")
ExpressionType = DefaultTypeVar("ExpressionType", default=InputType)
ViewType = TypeVar("ViewType", bound=Callable[..., Any])
UIType = TypeVar("UIType", bound=UI)


@dataclass(frozen=True, slots=True)
class ActionCall:
    action: str
    input: Any
    _owner: object | None = field(default=None, kw_only=True, repr=False, compare=False)
    _references: tuple[Expr[Any], ...] = field(
        default=(), kw_only=True, repr=False, compare=False
    )


class InputValidationError(ProtocolError):
    """Only schema failures are recoverable at the Runtime receive boundary."""


class Action(Generic[InputType, ExpressionType]):
    def __init__(
        self, name: str, schema: Schema[Any] | None = None, owner: object | None = None
    ):
        self.name, self._schema, self._owner = name, schema, owner

    def call(self, input: InputType | ExpressionType | Expr[InputType]) -> ActionCall:
        if self._schema is not None:
            input = compose(self._schema, input)
        return ActionCall(
            self.name,
            encode_input(input),
            _owner=self._owner,
            _references=references(input),
        )

    def compose(self, input: object) -> Expr[InputType]:
        if self._schema is None:
            raise DeclarationError("compose() requires a registered Action schema")
        return compose(self._schema, input)


class ActionContext(Generic[StateType]):
    def __init__(self, runtime: Runtime[StateType, Any]):
        self._runtime = runtime
        self._messages: list[dict[str, Any]] = []
        self._update_lock = asyncio.Lock()
        self._active = True

    @overload
    def update(self) -> AbstractAsyncContextManager[StateType]: ...
    @overload
    def update(
        self, mutator: Callable[[StateType], Any]
    ) -> Coroutine[Any, Any, None]: ...
    def update(self, mutator=None):
        return self._block() if mutator is None else self._mutate(mutator)

    @asynccontextmanager
    async def _block(self):
        task = asyncio.current_task()
        if getattr(self, "_owner", None) is task:
            raise DeclarationError("nested action updates are not supported")
        async with self._update_lock:
            if not self._active:
                raise DeclarationError("action has already completed")
            self._owner = task
            try:
                yield self._runtime.state
                self._runtime._revision += 1
                self._messages.extend(await self._runtime._render_all_and_send())
            finally:
                self._owner = None

    async def _mutate(self, mutator):
        async with self._block() as state:
            result = mutator(state)
            if inspect.isawaitable(result):
                await result


class App(Generic[StateType, UIType]):
    @overload
    def __init__(
        self: App[StateType, UI],
        state: StateType,
        *,
        resources: ResourceRegistry | None = None,
        version: WireVersion = "v0.9",
    ) -> None: ...
    @overload
    def __init__(
        self,
        state: StateType,
        *,
        catalog: Catalog[UIType],
        resources: ResourceRegistry | None = None,
        version: WireVersion = "v0.9",
    ) -> None: ...
    def __init__(
        self,
        state: StateType,
        *,
        catalog: Catalog[UIType] | None = None,
        resources: ResourceRegistry | None = None,
        version: WireVersion = "v0.9",
    ):
        self._version = version
        self.resources = resources or ResourceRegistry()
        self.state = state
        self.catalog = (
            catalog if catalog is not None else cast(Catalog[UIType], BASIC_CATALOG)
        )
        self._views: dict[str, Callable[[UIType, StateType], Any]] = {}
        self._actions: dict[str, tuple[Callable[..., Any], Schema[Any]]] = {}
        self._built = False
        self._owner = object()

    def surface(self, surface_id: str = "main") -> Callable[[ViewType], ViewType]:
        def register(view: ViewType) -> ViewType:
            if self._built:
                raise DeclarationError("app is already built")
            validate_declaration_surface_id(surface_id)
            if surface_id in self._views:
                raise DeclarationError(f"surface already registered: {surface_id!r}")
            self._views[surface_id] = view
            return view

        return register

    def mount(
        self, view: Callable[[StateType], None], *, surface_id: str = "main"
    ) -> None:
        if inspect.iscoroutinefunction(view):
            raise DeclarationError("Surface render functions must be synchronous")
        try:
            inspect.signature(view).bind(object())
        except TypeError as error:
            raise DeclarationError(
                "mount() render function must accept state only"
            ) from error

        def render(_ui: UIType, state: StateType) -> None:
            result = view(state)
            if inspect.isawaitable(result):
                if inspect.iscoroutine(result):
                    result.close()
                raise DeclarationError("Surface render functions must be synchronous")

        self.surface(surface_id)(render)

    @overload
    def action(
        self,
        handler: Callable[[InputType, ActionContext[StateType]], Any],
        *,
        name: str | None = None,
    ) -> Action[InputType]: ...
    @overload
    def action(
        self,
        handler: Callable[[InputType, ActionContext[StateType]], Any],
        *,
        name: str | None = None,
        schema: Schema[InputType],
    ) -> Action[InputType]: ...
    @overload
    def action(
        self, name: str | None = None, *, schema: InputSchema[InputType, ExpressionType]
    ) -> Callable[
        [Callable[[InputType, ActionContext[StateType]], Any]],
        Action[InputType, ExpressionType],
    ]: ...
    @overload
    def action(
        self, name: str | None = None, *, schema: Schema[InputType]
    ) -> Callable[
        [Callable[[InputType, ActionContext[StateType]], Any]],
        Action[InputType, InputType],
    ]: ...
    @overload
    def action(
        self, name: str | None = None
    ) -> Callable[
        [Callable[[InputType, ActionContext[StateType]], Any]], Action[InputType]
    ]: ...
    def action(self, handler=None, *, name=None, schema=None):
        if isinstance(handler, str):
            if name is not None:
                raise DeclarationError("Action name specified twice")
            name, handler = handler, None

        def register(handler):
            action_name = name or handler.__name__
            if self._built:
                raise DeclarationError("app is already built")
            if action_name in self._actions:
                raise DeclarationError(f"action already registered: {action_name!r}")
            try:
                inspect.signature(handler).bind(object(), object())
            except TypeError as error:
                raise DeclarationError(
                    "Action handler must accept input and context"
                ) from error
            declared = schema
            if declared is None:
                parameters = list(inspect.signature(handler).parameters.values())
                if not parameters:
                    raise DeclarationError(
                        "Action handler needs an input and context parameter"
                    )
                try:
                    annotation = get_type_hints(handler, include_extras=True).get(
                        parameters[0].name
                    )
                except (NameError, TypeError) as error:
                    raise DeclarationError(
                        "cannot resolve Action input annotation; specify schema="
                    ) from error
                if annotation is None:
                    # None is also a valid resolved annotation for a no-input action.
                    if parameters[0].annotation is inspect.Parameter.empty:
                        raise DeclarationError(
                            "Action input needs a type annotation or schema="
                        )
                    annotation = type(None)
                declared = from_type(annotation)
            else:
                if not isinstance(declared, Schema):
                    raise DeclarationError("schema= must be an input Schema")
                try:
                    parameters = list(inspect.signature(handler).parameters.values())
                    annotation = get_type_hints(handler, include_extras=True).get(
                        parameters[0].name
                    )
                    expected = from_type(annotation) if annotation is not None else None
                except (NameError, TypeError, DeclarationError):
                    expected = (
                        None  # An explicit schema can support custom domain types.
                    )
                if expected is not None and not compatible_type(declared, expected):
                    raise DeclarationError(
                        "Action schema and handler input annotation have different types"
                    )
            self._actions[action_name] = (handler, declared)
            return Action(action_name, declared, self._owner)

        return register(handler) if handler is not None else register

    def build(self) -> Runtime[StateType, UIType]:
        if self._built:
            raise DeclarationError("app is already built")
        self._built = True
        return Runtime(
            self.state,
            self.catalog,
            self._views,
            self._actions,
            self.resources,
            owner=self._owner,
            version=self._version,
        )

    async def start(self, transport: Transport | None = None) -> None:
        await self.build().start(transport)


class Runtime(Generic[StateType, UIType]):
    def __init__(
        self,
        state,
        catalog,
        views,
        actions,
        resources=None,
        *,
        owner=None,
        version: WireVersion = "v0.9",
    ):
        self._version = version
        self.resources = resources or ResourceRegistry()
        self.state, self.catalog = state, catalog
        self._views, self._actions = dict(views), dict(actions)
        self._reconciler = Reconciler(version=version)
        self._transport: Transport | None = None
        # A2UI retains sent definitions until the entire surface is deleted.
        self._published: dict[str, set[str]] = {}
        self._lock = asyncio.Lock()
        self._revision = 0
        self._started = False
        self._owner = owner
        self._ready = asyncio.Event()
        self._closed = asyncio.Event()
        self._stopping = asyncio.Event()
        self._shutdown_task: asyncio.Task[None] | None = None
        self._receive_task: asyncio.Future[Any] | None = None
        self._source = None
        self._tasks: set[asyncio.Task[Any]] = set()
        self._pending_updates: list[
            tuple[Callable[[StateType], Any], asyncio.Future[Any]]
        ] = []
        self._update_scheduled = False

    @property
    def app_revision(self):
        return self._revision

    def declaration(self, surface_id: str):
        try:
            view = self._views[surface_id]
        except KeyError as error:
            raise DeclarationError(f"unknown surface: {surface_id!r}") from error
        ui_type = self.catalog.ui_type or cast(type[UIType], UI)
        ui = ui_type(surface_id, self.catalog, lambda _: "")
        ui._render_scope.app = self._owner
        token = current_ui.set(ui)
        try:
            result = view(ui, self.state)
            if inspect.isawaitable(result):
                if inspect.iscoroutine(result):
                    result.close()
                raise DeclarationError("Surface render functions must be synchronous")
            return ui.build()
        finally:
            ui._render_scope.active = False
            current_ui.reset(token)

    def render(self, surface_id: str = "main") -> list[dict[str, Any]]:
        return self._reconciler.render(
            self.declaration(surface_id), self.catalog.wire_sites
        )

    def surface(self, surface_id: str = "main") -> list[dict[str, Any]]:
        return Reconciler(
            set(self._reconciler.capabilities), version=self._version
        ).render(self.declaration(surface_id), self.catalog.wire_sites)

    async def _render_all_and_send(self):
        messages = []
        for surface_id in self._views:
            current = self.render(surface_id)
            messages.extend(current)
            if self._transport:
                for message in current:
                    await self._transport.send(message)
                    if message["version"] != "1.0":
                        continue
                    if "createSurface" in message:
                        self._published[surface_id] = set()
                    if "deleteSurface" in message:
                        self._published.pop(surface_id, None)
                    if "updateComponents" in message:
                        self._published[surface_id].update(
                            node["id"]
                            for node in message["updateComponents"]["components"]
                        )
        return messages

    async def update(self, mutator):
        loop = asyncio.get_running_loop()
        future = loop.create_future()
        self._pending_updates.append((mutator, future))
        if not self._update_scheduled:
            self._update_scheduled = True
            loop.call_soon(lambda: asyncio.create_task(self._flush_updates()))
        return await future

    async def _flush_updates(self):
        async with self._lock:
            batch = self._pending_updates[:]
            self._pending_updates.clear()
            self._update_scheduled = False
            try:
                for mutator, _ in batch:
                    result = mutator(self.state)
                    if inspect.isawaitable(result):
                        await result
                    self._revision += 1
                messages = await self._render_all_and_send()
                for _, future in batch:
                    if not future.done():
                        future.set_result(messages)
            except Exception as error:  # noqa: BLE001 - propagate mutator failures to callers.
                for _, future in batch:
                    if not future.done():
                        future.set_exception(error)

    async def invoke(self, name: str, input: Any):
        return await self._invoke(name, input)

    async def _invoke(
        self,
        name: str,
        input: Any,
        source: tuple[str, str] | None = None,
        *,
        received: bool = False,
    ):
        async with self._lock:
            if source is not None:
                exists = self._reconciler.matches_action(*source, event_name=name)
                if exists is None:
                    # A preview must not consume the first render's initial diff.
                    preview = Reconciler(
                        self._reconciler.capabilities, version=self._version
                    )
                    preview.render(self.declaration(source[0]), self.catalog.wire_sites)
                    exists = preview.matches_action(*source, event_name=name)
                if not exists:
                    if received and source[1] in self._published.get(source[0], ()):
                        return []
                    raise ProtocolError("unknown action source")
            try:
                handler, schema = self._actions[name]
            except KeyError as error:
                raise ProtocolError(f"unknown action: {name!r}") from error
            context = ActionContext(self)
            try:
                value = schema.parse(input)
            except ProtocolError as error:
                raise InputValidationError(str(error)) from error
            try:
                result = handler(value, context)
                if inspect.isawaitable(result):
                    await result
            finally:
                context._active = False
                # Finish an in-flight update before releasing the Runtime lock.
                async with context._update_lock:
                    pass
            return context._messages

    async def handle(self, message: dict[str, Any]):
        return await self._handle(message, received=False)

    async def _handle(self, message: dict[str, Any], *, received: bool):
        if "version" in message and message["version"] != self._version:
            raise ProtocolError("A2UI version mismatch")
        if message.get("version") == "1.0":
            validate_client(
                message,
                self._views,
                BASIC_V1 if self.catalog.id == BASIC_CATALOG.id else self.catalog.id,
            )
            if "error" in message:
                return []
        if message.get("type") == "getSurface":
            if not isinstance(message.get("surface"), str):
                raise ProtocolError("getSurface must contain string surface")
            return self.surface(message["surface"])
        if message.get("type") == "invoke":
            if not isinstance(message.get("action"), str):
                raise ProtocolError("invoke must contain string action")
            return await self.invoke(message["action"], message.get("input"))
        if "error" in message:
            error = message["error"]
            valid = (
                message.get("version") == "v0.9"
                and "action" not in message
                and isinstance(error, dict)
                and "code" in error
                and isinstance(error.get("surfaceId"), str)
                and isinstance(error.get("message"), str)
            )
            if valid and error["code"] == "VALIDATION_FAILED":
                valid = isinstance(error.get("path"), str) and set(error) == {
                    "code",
                    "surfaceId",
                    "path",
                    "message",
                }
            if not valid:
                raise ProtocolError("invalid client error report")
            # Client reports describe renderer failures; they do not invoke an action.
            return []
        payload = message.get("action")
        if (
            message.get("version") != self._version
            or not isinstance(payload, dict)
            or not isinstance(payload.get("surfaceId"), str)
            or payload["surfaceId"] not in self._views
        ):
            raise ProtocolError("invalid action surface or version")
        name = payload.get("name") if isinstance(payload, dict) else None
        if not isinstance(name, str):
            raise ProtocolError("action must contain string name")
        context = payload.get("context") or {}
        source = (
            (payload["surfaceId"], payload["sourceComponentId"])
            if self._version == "1.0"
            else None
        )
        return await self._invoke(
            name, context.get("input", payload.get("input")), source, received=received
        )

    dispatch = handle

    async def ready(self):
        await self._ready.wait()

    def spawn(self, coroutine):
        task = asyncio.create_task(coroutine)
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)
        return task

    async def shutdown(self):
        if self._shutdown_task is not None:
            # Cleanup hooks and canceled tasks may repeat this request. The
            # completion barrier for concurrent callers is wait_closed().
            return
        self._stopping.set()
        self._shutdown_task = asyncio.create_task(
            self._finish_shutdown(asyncio.current_task())
        )
        await asyncio.shield(self._shutdown_task)

    async def _finish_shutdown(self, caller):
        # The receive task contains only anext(), never an action or start()'s
        # finally block. Canceling it cannot recursively await this shutdown.
        try:
            try:
                if self._receive_task is not None:
                    self._receive_task.cancel()
                    await asyncio.gather(self._receive_task, return_exceptions=True)
                if self._source is not None:
                    close = getattr(self._source, "aclose", None)
                    if close is not None:
                        await close()
            finally:
                stop = getattr(self._transport, "stop_receiving", None)
                if stop is not None:
                    await stop()
        finally:
            tasks = [task for task in self._tasks if task is not caller]
            for task in tasks:
                task.cancel()
            if tasks:
                await asyncio.gather(*tasks, return_exceptions=True)
            try:
                self.resources.close()
            finally:
                self._closed.set()

    async def wait_closed(self):
        await self._closed.wait()

    async def start(self, transport: Transport | None = None):
        if self._started:
            raise DeclarationError("runtime has already been started")
        if self._stopping.is_set():
            raise DeclarationError("runtime has already been shut down")
        self._started = True
        failed = False
        try:
            async with self._lock:
                self._transport = transport or StdioTransport()
                self._reconciler = Reconciler(
                    set(self._transport.capabilities), version=self._version
                )
                self._transport.resources = self.resources
                self._source = aiter(self._transport.receive())
                await self._transport.send(hello())
                await self._render_all_and_send()
                self._ready.set()
            while not self._stopping.is_set():
                self._receive_task = asyncio.ensure_future(anext(self._source))
                try:
                    message = await self._receive_task
                except StopAsyncIteration:
                    break
                except asyncio.CancelledError:
                    if self._stopping.is_set():
                        break
                    raise
                finally:
                    self._receive_task = None
                if self._stopping.is_set():
                    break
                try:
                    responses = await self._handle(message, received=True)
                except InputValidationError:
                    continue
                if message.get("type") == "getSurface":
                    for response in responses:
                        await self._transport.send(response)
        except BaseException:
            failed = True
            raise
        finally:
            closing = (
                self.shutdown()
                if self._shutdown_task is None
                else asyncio.shield(self._shutdown_task)
            )
            if failed:
                # Preserve the receive/action failure, including cancellation.
                with suppress(BaseException):
                    await closing
            else:
                await closing
