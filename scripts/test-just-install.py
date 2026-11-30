"""Exercise just install in a disposable checkout with a tiny native executable."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

REPO = Path(__file__).resolve().parents[1]


def write_source(src, version):
    src.write_text(
        'fn main() {\n'
        f'    println!("{version}");\n'
        '    if std::env::args().nth(1).as_deref() == Some("hold") {\n'
        '        std::io::stdin().read_line(&mut String::new()).unwrap();\n'
        f'        println!("{version}");\n'
        '    }\n}\n',
        encoding="utf-8",
    )


def check(root):
    shutil.copy2(REPO / "justfile", root)
    (root / "scripts").mkdir()
    shutil.copy2(REPO / "scripts/install-cli-windows.ps1", root / "scripts")
    crate = root / "crates/magistr-cli"
    (crate / "src").mkdir(parents=True)
    manifest = crate / "Cargo.toml"
    manifest.write_text(
        '[package]\nname="magistr-cli"\nversion="0.1.0"\nedition="2021"\n'
        '[[bin]]\nname="magistr"\npath="src/main.rs"\n',
        encoding="utf-8",
    )
    src = crate / "src/main.rs"
    install = root / "install root"
    env = dict(os.environ, CARGO_INSTALL_ROOT=str(install),
               CARGO_TARGET_DIR=str(root / "build root"), CARGO_NET_OFFLINE="true")

    def run(*args, expect_success=True):
        result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
        if (result.returncode == 0) != expect_success:
            raise AssertionError(f"{args}: exit {result.returncode}\n{result.stdout}{result.stderr}")
        return result.stdout.strip()

    exe = install / "bin" / ("magistr.exe" if os.name == "nt" else "magistr")
    write_source(src, "old")
    run("cargo", "generate-lockfile", "--manifest-path", manifest)
    run("just", "install")
    assert run(exe) == "old"
    with subprocess.Popen([exe, "hold"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True) as old:
        try:
            assert old.stdout.readline().strip() == "old"
            write_source(src, "new")
            run("just", "install")
            assert run(exe) == "new"
        finally:
            old.stdin.close()
        assert old.stdout.readline().strip() == "old"
    assert old.returncode == 0
    assert "magistr-cli v0.1.0" in run("cargo", "install", "--list")
    src.write_text('compile_error!("intentional fixture build failure");', encoding="utf-8")
    run("just", "install", expect_success=False)
    assert run(exe) == "new"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="magistr install test ") as tmp:
        check(Path(tmp))
    print("Passed first install, live upgrade, Cargo registration and failed-build recovery.")
