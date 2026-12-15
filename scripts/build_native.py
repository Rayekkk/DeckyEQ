# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
"""Build the LADSPA stereo stage for every processor, or only for the ones named: bin/deckyeq_dsp.so (x86_64) and
bin/deckyeq_dsp-aarch64.so. On Windows it compiles through WSL.
`npm run package` builds it every time, so a ZIP never carries a library older than native/deckyeq_dsp.c."""
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = "native/deckyeq_dsp.c"
# No fused multiply-add (ARM's default), so both processors compute the same samples.
FLAGS = ["-std=c11", "-O2", "-fPIC", "-shared", "-ffp-contract=off", "-fvisibility=hidden", "-Wall", "-Wextra", "-Werror",
         "-fstack-protector-strong", "-fstack-clash-protection", "-D_FORTIFY_SOURCE=2", "-Wl,-z,relro,-z,now", "-Wl,--as-needed"]
TARGETS = {"x86_64": ("bin/deckyeq_dsp.so", "-fcf-protection=full"),
           "aarch64": ("bin/deckyeq_dsp-aarch64.so", "-mbranch-protection=standard")}


def compiler(cpu):
    if cpu == ("x86_64" if sys.platform == "win32" else platform.machine()):
        return "gcc"
    cross = f"{cpu}-linux-gnu-gcc"
    if sys.platform != "win32" and not shutil.which(cross):
        package = f"gcc-{cpu.replace('_', '-')}-linux-gnu"
        libc = f"libc6-dev-{'arm64' if cpu == 'aarch64' else 'amd64'}-cross"
        if os.environ.get("GITHUB_ACTIONS") != "true":
            raise SystemExit(f"The audio stage for {cpu} needs {cross} (Debian and Ubuntu: {package}).")
        # Here and not in a workflow step: the shared release workflow runs only `npm run check`.
        subprocess.run(["sudo", "apt-get", "update", "-q"], check=True)
        subprocess.run(["sudo", "apt-get", "install", "-qy", "--no-install-recommends", package, libc],
                       check=True)
    return cross


def main():
    (ROOT / "bin").mkdir(exist_ok=True)
    if sys.platform == "win32" and not shutil.which("wsl"):
        raise SystemExit("Building the audio stage needs gcc; on Windows install WSL with gcc and gcc-aarch64-linux-gnu.")
    for cpu in sys.argv[1:] or TARGETS:
        output, flag = TARGETS[cpu]
        command = [compiler(cpu), *FLAGS, flag, "-o", output, SOURCE, "-lm"]
        subprocess.run(["wsl", "-e", *command] if sys.platform == "win32" else command, cwd=ROOT, check=True)
        print(f"Built {output}")


if __name__ == "__main__":
    main()
