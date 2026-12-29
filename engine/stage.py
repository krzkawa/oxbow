#!/usr/bin/env python3
"""One stage of the engine build on GitHub's Windows and macOS machines.

Does there what stage.sh does on Linux: fetches and patches the source, takes
up the files that the stage before compiled, compiles until the time is up,
and hands everything over again.

Usage: stage.py <x64|arm64> <work folder> <minutes to compile>
Reads <work>/out.tar.zst if it is there and always writes it again. Writes
<work>/engine, ready to use as CEF_PATH, once the build is finished.
"""

import datetime
import glob
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request

arch, work, minutes = sys.argv[1], os.path.abspath(sys.argv[2]), int(sys.argv[3])
here = os.path.dirname(os.path.abspath(__file__))
windows = sys.platform == "win32"
src = os.path.join(work, "chromium", "src")
out_name = f"Release_GN_{arch}"
out = os.path.join(src, "out", out_name)
pins = dict(
    line.strip().split("=", 1) for line in open(f"{here}/engine.env") if re.match(r"\w+=", line)
)

# Like the Linux engine: no link-time optimisation, which needs far more memory
# than these machines have.
defines = (
    "is_official_build=true use_thin_lto=false is_cfi=false chrome_pgo_phase=0 symbol_level=0 "
    "blink_symbol_level=0 v8_symbol_level=0 use_siso=false use_remoteexec=false "
    "treat_warnings_as_errors=false"
)
if not windows:
    defines += " enable_dsyms=false enable_stripping=true"
os.environ.update(
    PATH=os.path.join(work, "depot_tools") + os.pathsep + os.environ["PATH"],
    DEPOT_TOOLS_WIN_TOOLCHAIN="0",
    GN_OUT_CONFIGS=out_name,
    GN_DEFINES=defines,
    CEF_ENABLE_ARM64="1",
    CEF_ENABLE_AMD64="1",
    PYTHONUTF8="1",
)


def say(text):
    print(f"{datetime.datetime.now():%H:%M:%S} {text}", flush=True)


def run(what, command, cwd=work, tail=60):
    """Runs a command with its output in a log, and shows the log's end if it fails."""
    say(what)
    log = os.path.join(work, what.replace(" ", "-") + ".log")
    with open(log, "wb") as f:
        code = subprocess.call(
            command, cwd=cwd, stdout=f, stderr=subprocess.STDOUT, shell=isinstance(command, str)
        )
    if code:
        lines = open(log, encoding="utf-8", errors="replace").read().splitlines()
        print("\n".join(lines[-tail:]), flush=True)
    return code


def must(*args, **kwargs):
    if run(*args, **kwargs):
        sys.exit(1)


def ninja(what, targets, seconds):
    """Compiles for at most this long. Returns "done", "time" or "failed"."""
    say(what)
    exe = os.path.join(src, "third_party", "ninja", "ninja" + (".exe" if windows else ""))
    log = os.path.join(work, what.replace(" ", "-") + ".log")
    with open(log, "wb") as f:
        own = {} if windows else {"start_new_session": True}
        job = subprocess.Popen(
            [exe, "-k", "0", "-C", out, *targets], cwd=src, stdout=f, stderr=subprocess.STDOUT, **own
        )
        try:
            result = "failed" if job.wait(max(seconds, 1)) else "done"
        except subprocess.TimeoutExpired:
            result = "time"
            # Ninja compiles again whatever it hadn't written down as finished.
            if windows:
                subprocess.call(
                    ["taskkill", "/T", "/F", "/PID", str(job.pid)], stdout=subprocess.DEVNULL
                )
            else:
                os.killpg(job.pid, 2)
            job.wait()
    lines = open(log, encoding="utf-8", errors="replace").read().splitlines()
    print("\n".join([l[:300] for l in lines if re.match(r"\[\d+/", l)][-3:]), flush=True)
    if result == "failed":
        bad = [i for i, l in enumerate(lines) if "FAILED" in l][:4]
        for i in bad:
            print("\n".join(l[:600] for l in lines[i : i + 40]), flush=True)
        if not bad:
            print("\n".join(lines[-60:]), flush=True)
    say(f"{what}: {result}")
    return result


os.makedirs(work, exist_ok=True)
urllib.request.urlretrieve(
    "https://raw.githubusercontent.com/chromiumembedded/cef/"
    f"{pins['checkout']}/tools/automate/automate-git.py",
    os.path.join(work, "automate-git.py"),
)
fetch = [
    sys.executable, "automate-git.py", f"--download-dir={work}", f"--branch={pins['branch']}",
    f"--checkout={pins['checkout']}", "--no-chromium-history", f"--{arch}-build",
    "--no-build", "--no-distrib",
]  # fmt: skip
if run("fetch", fetch):
    time.sleep(120)
    shutil.rmtree(os.path.join(work, "chromium"), ignore_errors=True)
    must("fetch again", fetch)
os.environ["DEPOT_TOOLS_UPDATE"] = "0"

# Applies CEF's own patches and writes the build files.
must("hook", [sys.executable, "tools/gclient_hook.py"], cwd=os.path.join(src, "cef"))
patches = sorted(glob.glob(f"{here}/*.patch"))
for patch in patches:
    must("patch " + os.path.basename(patch), ["git", "apply", patch], cwd=src)

# Every stage checks the source out again. Ninja goes by file dates, so give
# unchanged files one fixed old date, and Oxbow's changes their real one.
say("dates")
old = datetime.datetime(2020, 1, 1, tzinfo=datetime.timezone.utc).timestamp()
links = {} if windows else {"follow_symlinks": False}
for folder, folders, files in os.walk(src):
    if folder == src and "out" in folders:
        folders.remove("out")
    for name in files if windows else files + [
        d for d in folders if os.path.islink(os.path.join(folder, d))
    ]:
        try:
            os.utime(os.path.join(folder, name), (old, old), **links)
        except OSError as e:
            say(f"no date: {e}")
stamp = int(
    subprocess.check_output(["git", "log", "-1", "--format=%ct", "--", "*.patch"], cwd=here)
)
changed = sorted(
    {m for p in patches for m in re.findall(r"^\+\+\+ b/(\S+)", open(p, encoding="utf-8").read(), re.M)}
)
for path in changed:
    os.utime(os.path.join(src, path), (stamp, stamp))

packed = os.path.join(work, "out.tar.zst")
# Windows and macOS both come with bsdtar, which keeps exact file dates.
tar = r"C:\Windows\System32\tar.exe" if windows else "/usr/bin/tar"
if os.path.exists(packed):
    say("take up finished files")
    args = open(f"{out}/args.gn", encoding="utf-8").read()
    shutil.rmtree(os.path.join(src, "out"))
    must("unpack", f'zstd -dc "{packed}" | "{tar}" -xf - -C "{src}"')
    os.remove(packed)
    # Writing the same text again would still change the date.
    if open(f"{out}/args.gn", encoding="utf-8").read() != args:
        open(f"{out}/args.gn", "w", encoding="utf-8").write(args)
must("gn", f"gn gen out/{out_name}", cwd=src)
print(open(f"{out}/args.gn", encoding="utf-8").read(), flush=True)

# Oxbow's own C++ files first, so a mistake there shows within the first stage
# and not hours later.
end = time.monotonic() + minutes * 60
ours = [f"../../{p}^" for p in changed if p.endswith(".cc")]
result = ninja("our files", ours, minutes * 60)
if result == "failed":
    sys.exit(1)
if result == "done":
    targets = ["cefclient"] + (["bootstrap", "bootstrapc"] if windows else [])
    result = ninja("engine", targets, end - time.monotonic())
if result == "done":
    must(
        "package",
        [
            sys.executable, "make_distrib.py", f"--output-dir={work}/distrib", "--allow-partial",
            "--ninja-build", f"--{arch}-build", "--minimal", "--no-docs", "--no-archive",
            "--no-symbols",
        ],
        cwd=os.path.join(src, "cef", "tools"),
    )  # fmt: skip
    made = glob.glob(f"{work}/distrib/*_minimal")[0].replace("\\", "/")
    # "bash" alone can mean the Linux subsystem on Windows.
    bash = r"C:\Program Files\Git\bin\bash.exe" if windows else "bash"
    must(
        "pack",
        [bash, f"{here}/pack.sh".replace("\\", "/"), made, f"{work}/engine".replace("\\", "/")],
    )
must("hand over", f'"{tar}" --format pax -cf - out | zstd -T0 -3 -q -o "{packed}"', cwd=src)
say(f"{os.path.getsize(packed) >> 20} MB to hand over, {shutil.disk_usage(work).free >> 30} GB free")
sys.exit(result == "failed")
