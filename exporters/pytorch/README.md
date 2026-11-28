# PyTorch training exporter

Publish one training process as an Omochi service. From the repository root,
install the exporter in the Python 3.11+ environment where the model runs.
Building the SDK's native local transport from the same checkout requires Rust.

```sh
python -m pip install ./packages/sdk/python ./exporters/pytorch
```

Use the PyTorch build appropriate to your CPU/CUDA environment. The exporter
does not select or replace it. For the CPU example on Linux, install PyTorch
with `pip install torch --index-url https://download.pytorch.org/whl/cpu`.

Import `report` and call it once at the end of each epoch with the metrics
already computed by your training loop:

```python
from omochi_torch import report

# Inside the loop, after validation:
report(
    epoch=epoch,
    step=global_step,
    train_loss=loss.item(),
    validation_loss=validation_loss,
    gradient_norm=gradient_norm,
    learning_rate=optimizer.param_groups[0]["lr"],
    device=device,
)
```

The first call publishes **Training** with status (defaults to "Training"),
epoch, step, reported metrics and UTC update time. The service ID defaults to a
unique `training-<uuid>` for this run. Set `OMOCHI_TORCH_RUN_ID` to reconnect a
saved board to a stable service ID, and `OMOCHI_TORCH_NAME` for a display name.
Use distinct service IDs for concurrent runs. Call `omochi_torch.close()` when
finishing a run in a notebook. Normal process exit unpublishes the service.

Run a local Dashboard with `omochi-ui hub`, then start the example:

```sh
python exporters/pytorch/examples/train.py --timing --epochs 120
```

Create a board in the printed Dashboard URL. Select **PyTorch training**, add
**Training** and **Step timing**, and save. Watch the epoch and loss change.
Stop the trainer with Ctrl+C. The saved panels show the Dashboard's unavailable
state while the service is offline.

- **Step timing** is published when a report contains a `StepTiming`. Wrap data
  loading, forward, backward and optimizer step with its `measure` context
  manager, then pass the object as `timing=` in the report. Values are wall
  time in milliseconds for the indicated step. The example synchronizes the
  CUDA device at measurement boundaries; timing is opt-in.
- **GPU** is published when utilization and total/free memory can be sampled.
  On a CUDA machine with a working NVIDIA driver, install with
  `python -m pip install ./packages/sdk/python './exporters/pytorch[gpu]'`.
  Run the example with `--device cuda --timing` and add
  all three surfaces from that service to the board. Each GPU row reports
  device utilization and used/total memory (MiB). When `device` is omitted,
  sampling covers visible GPUs after CUDA initialization. Specifying `cpu`
  disables GPU sampling.

To use a standalone renderer on a Unix host, set `OMOCHI_TORCH_STDIO=1`:

```sh
OMOCHI_TORCH_STDIO=1 omochi-ui dev --port 5557 -- python exporters/pytorch/examples/train.py --timing
```

In another terminal, start the [development preview frontend](../../packages/dev-server/README.md)
with `bun run --filter @omochi-ui/dev-server dev` from a built checkout. Open
the preview URL printed by the bridge. Alternatively, launch the same command following
`--` as a child and feed its stdout JSONL to your renderer. Keep stdout
reserved for A2UI and send training logs to stderr.
The renderer can leave stdin closed. A custom host must keep reading stdout
while training runs because a full pipe blocks the reporting call. If the host
closes the pipe, the exporter stops sending updates and training continues.
Calling `close()` removes the run’s surfaces from the stream so another run
can publish to the same renderer.

**Renderer contract.** A2UI v0.9 Basic Catalog. Every surface uses Column and
Text with literal values. There are no data references or Actions. SDK
component updates carry subsequent samples. GPU availability can create or
delete its surface during a run.

See the [shared compatibility fixtures and test commands](../README.md#compatibility-checks).
