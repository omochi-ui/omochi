"""A small regression problem on CPU or one CUDA device."""

import argparse
import time
from contextlib import nullcontext

import torch
from omochi_torch import StepTiming, report


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--device", choices=["cpu", "cuda"], default="cpu")
    parser.add_argument("--timing", action="store_true")
    parser.add_argument("--epochs", type=int, default=20)
    parser.add_argument(
        "--interval", type=float, default=1, help="seconds between reports"
    )
    args = parser.parse_args()

    torch.manual_seed(42)
    model = torch.nn.Linear(1, 1).to(args.device)
    optimizer = torch.optim.SGD(model.parameters(), lr=0.05)
    for epoch in range(1, args.epochs + 1):
        timing = (
            StepTiming(epoch, torch.cuda.synchronize if args.device == "cuda" else None)
            if args.timing
            else None
        )
        measure = timing.measure if timing else lambda _: nullcontext()
        with measure("data loading"):
            x = torch.rand(32, 1, device=args.device)
            y = 3 * x + 1
        with measure("forward"):
            loss = torch.nn.functional.mse_loss(model(x), y)
        with measure("backward"):
            optimizer.zero_grad()
            loss.backward()
            norm = torch.nn.utils.clip_grad_norm_(model.parameters(), 10)
        with measure("optimizer step"):
            optimizer.step()
        with torch.no_grad():
            vx = torch.rand(8, 1, device=args.device)
            validation = torch.nn.functional.mse_loss(model(vx), 3 * vx + 1)
        report(
            epoch=epoch,
            step=epoch,
            train_loss=loss.item(),
            validation_loss=validation.item(),
            gradient_norm=norm.item(),
            learning_rate=optimizer.param_groups[0]["lr"],
            timing=timing,
            device=args.device,
        )
        time.sleep(args.interval)


if __name__ == "__main__":
    main()
