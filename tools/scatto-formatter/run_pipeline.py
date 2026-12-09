import argparse
import errno
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
TARGET_DIR = REPO / os.environ.get("CARGO_TARGET_DIR", "target")
MAX_SOURCE_BYTES = 16 * 1024 * 1024
MAX_BUFFERED_SOURCE_BYTES = 2 * 1024 * 1024
MAX_BUFFERED_OUTPUT_BYTES = 4 * 1024 * 1024


def connect_writer(fifo, reader):
    deadline = time.monotonic() + 30
    while True:
        try:
            fd = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
        except OSError as error:
            if error.errno != errno.ENXIO:
                raise
            if reader.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("formatter could not open the token stream") from error
            time.sleep(0.001)
        else:
            try:
                os.set_blocking(fd, True)
                return os.fdopen(fd, "wb", buffering=0)
            except BaseException:
                os.close(fd)
                raise


def buffer_output(stream, staged):
    chunks = []
    remaining = MAX_BUFFERED_OUTPUT_BYTES
    while chunk := stream.read(64 * 1024):
        remaining -= len(chunk)
        if remaining < 0:
            staged.writelines(chunks)
            chunks.clear()
            staged.write(chunk)
            shutil.copyfileobj(stream, staged)
            return None
        chunks.append(chunk)
    return chunks


def format_source(source, exporter, renderer, output):
    inputs = ROOT / ".scatto" / "inputs"
    inputs.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=inputs) as directory:
        work = Path(directory)
        snapshot = work / "source.sctt"
        with Path(source).open("rb") as original, snapshot.open("wb") as copy:
            remaining = MAX_SOURCE_BYTES + 1
            while remaining and (chunk := original.read(min(remaining, 64 * 1024))):
                copy.write(chunk)
                remaining -= len(chunk)
            if not remaining:
                raise RuntimeError("source exceeds the 16 MiB file limit")
        fifo = work / "tokens"
        os.mkfifo(fifo, mode=0o600)
        grants = {
            "SCATTO_ENV_ARGS_ALLOWED": "1",
            "SCATTO_FS_READ_ROOT_COUNT": "1",
            "SCATTO_FS_READ_ROOT_0": directory,
        }
        exporter, renderer = (Path(path).resolve() for path in (exporter, renderer))
        children = []
        source_bytes = MAX_SOURCE_BYTES + 1 - remaining
        pipe_output = source_bytes <= MAX_BUFFERED_SOURCE_BYTES
        with (
            tempfile.TemporaryFile(dir=directory) as staged,
            tempfile.TemporaryFile(dir=directory) as diagnostics,
        ):
            try:
                layout = subprocess.Popen(
                    [renderer, fifo], cwd=ROOT, env=grants,
                    stdout=subprocess.PIPE, stderr=diagnostics,
                )
                children.append(layout)
                with layout.stdout:
                    apply = subprocess.Popen(
                        [exporter, "--apply", snapshot], stdin=layout.stdout,
                        stdout=subprocess.PIPE if pipe_output else staged, stderr=diagnostics,
                    )
                    children.append(apply)
                with connect_writer(fifo, layout) as writer:
                    tokens = subprocess.Popen([exporter, snapshot], stdout=writer, stderr=diagnostics)
                    children.append(tokens)

                chunks = None
                if pipe_output:
                    with apply.stdout:
                        chunks = buffer_output(apply.stdout, staged)
                statuses = [process.wait() for process in children]
                if any(statuses):
                    diagnostics.seek(0)
                    message = diagnostics.read(8192).decode("utf-8", errors="replace").strip()
                    raise RuntimeError(message or f"formatter stages exited with {statuses}")
                if chunks is None:
                    staged.seek(0)
                    shutil.copyfileobj(staged, output)
                else:
                    for chunk in chunks:
                        output.write(chunk)
            finally:
                for process in children:
                    if process.poll() is None:
                        process.kill()
                    process.wait()


def main():
    parser = argparse.ArgumentParser(description="Run the experimental Scatto formatter.")
    parser.add_argument("source", type=Path)
    parser.add_argument("--exporter", type=Path, default=TARGET_DIR / "release/examples/fmt_tokens")
    parser.add_argument("--renderer", type=Path, default=ROOT / "dist/program")
    args = parser.parse_args()
    try:
        format_source(args.source, args.exporter, args.renderer, sys.stdout.buffer)
    except (OSError, RuntimeError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
