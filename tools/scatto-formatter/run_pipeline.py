import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
TARGET_DIR = REPO / os.environ.get("CARGO_TARGET_DIR", "target")
MAX_BUFFERED_SOURCE_BYTES = 2 * 1024 * 1024
MAX_BUFFERED_OUTPUT_BYTES = 4 * 1024 * 1024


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
    source = Path(source)
    source_bytes = source.stat().st_size
    pipe_output = source_bytes <= MAX_BUFFERED_OUTPUT_BYTES
    inputs = ROOT / ".scatto" / "inputs"
    inputs.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=inputs) as directory:
        work = Path(directory)
        fifo = work / "tokens"
        changed_output = work / "changed"
        os.mkfifo(fifo, mode=0o600)
        grants = {
            "SCATTO_ENV_ARGS_ALLOWED": "1",
            "SCATTO_FS_READ_ROOT_COUNT": "1",
            "SCATTO_FS_READ_ROOT_0": directory,
        }
        exporter, renderer = (Path(path).resolve() for path in (exporter, renderer))
        children = []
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
                command = [exporter, "--pipeline", source, fifo]
                if pipe_output and source_bytes > MAX_BUFFERED_SOURCE_BYTES:
                    command.append(changed_output)
                with layout.stdout:
                    worker = subprocess.Popen(
                        command, stdin=layout.stdout,
                        stdout=subprocess.PIPE if pipe_output else staged, stderr=diagnostics,
                    )
                    children.append(worker)
                chunks = None
                if pipe_output:
                    with worker.stdout:
                        chunks = buffer_output(worker.stdout, staged)
                status = worker.wait()
                if status and layout.poll() is None:
                    layout.kill()
                statuses = [status, layout.wait()]
                if any(statuses):
                    diagnostics.seek(0)
                    message = diagnostics.read(8192).decode("utf-8", errors="replace").strip()
                    raise RuntimeError(message or f"formatter stages exited with {statuses}")
                if changed_output.exists():
                    with changed_output.open("rb") as formatted:
                        shutil.copyfileobj(formatted, output)
                elif chunks is None:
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
