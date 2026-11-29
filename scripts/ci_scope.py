"""Select heavy PR checks conservatively from the checked-out merge commit."""

import os
import subprocess
import sys

# These applications are leaf consumers, not inputs to the other applications.
# All shared packages, fixtures, tool/config changes, and unknown paths run all
# checks. Keep workspace manifests conservative even inside a leaf application.
LEAVES = ("site", "mobile-site", "dashboard", "mobile")
SCOPES = {
    "native": frozenset(LEAVES),
    "local_sdk": frozenset(LEAVES),
    "docker": frozenset(LEAVES),
    "mobile": frozenset(("site", "mobile-site", "dashboard")),
}


def isolated_leaf(path):
    parts = path.split("/")
    if len(parts) < 3 or parts[0] != "apps" or parts[1] not in LEAVES:
        return None
    if parts[-1] in {
        "package.json",
        "bun.lock",
        "bun.lockb",
        "bunfig.toml",
        ".npmrc",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    }:
        return None
    return parts[1]


def select(paths):
    # An empty or untrustworthy diff must never suppress checks.
    leaves = {isolated_leaf(path) for path in paths}
    return {
        scope: not leaves or not leaves.issubset(ignored)
        for scope, ignored in SCOPES.items()
    }


def git(*args):
    return subprocess.check_output(["git", *args])


def changed_paths(base, head):
    # checkout fetches the PR merge commit and both parents. Diff the actual
    # tested tree against its first parent, not a possibly stale branch ref.
    if not base or not head or git("rev-parse", "HEAD").decode().strip() != head:
        return []
    if git("rev-parse", "HEAD^1").decode().strip() != base:
        return []
    # Treat moves as deletion + addition, so both old and new paths count.
    result = git("diff", "--name-only", "-z", "--no-renames", base, head, "--")
    return [os.fsdecode(path) for path in result.split(b"\0") if path]


def main():
    try:
        paths = changed_paths(os.environ.get("BASE_SHA"), os.environ.get("HEAD_SHA"))
    except (OSError, subprocess.SubprocessError, UnicodeError) as error:
        print(
            f"Could not determine PR scope; running all checks: {error}",
            file=sys.stderr,
        )
        paths = []
    for scope, enabled in select(paths).items():
        print(f"{scope}={str(enabled).lower()}")


if __name__ == "__main__":
    main()
