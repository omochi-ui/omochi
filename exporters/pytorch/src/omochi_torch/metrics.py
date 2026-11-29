from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import dataclass, field
from time import perf_counter

from omochi_ui import App, ui

PHASES = ("data loading", "forward", "backward", "optimizer step")


@dataclass
class StepTiming:
    """Wall-clock intervals for one step. Supply cuda.synchronize for GPU timing."""

    step: int
    synchronize: Callable[[], None] | None = None
    durations: dict[str, float] = field(default_factory=dict, init=False)

    @contextmanager
    def measure(self, phase: str) -> Iterator[None]:
        if phase not in PHASES:
            raise ValueError(f"unknown step phase {phase!r}")
        if self.synchronize:
            self.synchronize()
        started = perf_counter()
        yield
        if self.synchronize:
            self.synchronize()
        self.durations[phase] = (
            self.durations.get(phase, 0) + (perf_counter() - started) * 1000
        )


def cuda_rows(device=None):
    import torch

    if device is not None and torch.device(device).type != "cuda":
        return {}
    if not torch.cuda.is_initialized():
        return {}
    devices = (
        range(torch.cuda.device_count())
        if device is None
        else [torch.device(device).index]
    )
    errors = (ImportError, RuntimeError, OSError)
    try:
        from pynvml import NVMLError
    except ImportError:
        pass
    else:
        errors += (NVMLError,)
    result = {}
    for index in devices:
        index = torch.cuda.current_device() if index is None else index
        try:
            utilization = torch.cuda.utilization(index)
            free, total = torch.cuda.mem_get_info(index)
            name = torch.cuda.get_device_name(index)
        except errors:
            continue
        result[f"GPU {index} · {name}"] = (
            f"{utilization}% · {(total - free) / 2**20:.0f} / {total / 2**20:.0f} MiB"
        )
    return result


class TrainingSurfaces:
    """Reconcile only surfaces for metrics available during this run."""

    def __init__(self):
        self.runtimes = {}

    def render(self, surface, rows):
        if surface not in self.runtimes:
            app = App({})

            def view(values):
                ui.text(surface, key="title", variant="h2")
                for label, value in values.items():
                    ui.text(f"{label}: {value}", key=label)

            app.mount(view, surface_id=surface)
            self.runtimes[surface] = app.build()
        runtime = self.runtimes[surface]
        runtime.state.clear()
        runtime.state.update(rows)
        return runtime.render(surface)

    def report(self, training, gpu, timing):
        messages = self.render("Training", training)
        if gpu:
            messages.extend(self.render("GPU", gpu))
        elif self.runtimes.pop("GPU", None) is not None:
            messages.append({"version": "v0.9", "deleteSurface": {"surfaceId": "GPU"}})
        if timing is not None:
            if not all(phase in timing.durations for phase in PHASES):
                raise ValueError("timing requires measurements for all four phases")
            rows = {"Step": timing.step}
            rows.update(
                {phase: f"{timing.durations[phase]:.3f} ms" for phase in PHASES}
            )
            messages.extend(self.render("Step timing", rows))
        return messages
