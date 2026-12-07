"""配布物に入れる THIRD_PARTY_LICENSES.txt を作る。

使い方(プロジェクトのフォルダーで): python -I tools/make-licenses.py
- exe に入る部品(実行時の依存)だけを cargo tree で数え、各部品に同梱のライセンス文を載せる
- 依存を変えたら作り直す
"""
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
REG = pathlib.Path.home() / ".cargo" / "registry" / "src"
RUST_LIC = pathlib.Path.home() / ".rustup" / "toolchains" / "stable-x86_64-pc-windows-gnu" / "share" / "doc" / "rust" / "licenses"

# exe に入る部品(proc-macro はビルドの時だけ使うので除く)
out = subprocess.run(
    ["cargo", "tree", "-e", "normal", "--prefix", "none", "-f", "{p}|{l}|{r}"],
    cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True,
).stdout
crates = {}
for line in out.splitlines():
    p, lic, repo = (line.replace(" (*)", "").split("|") + ["", ""])[:3]
    if "proc-macro" in p or p.startswith("wallpaper-launcher") or not p.strip():
        continue
    name, ver = p.split()[:2]
    crates[(name, ver.lstrip("v"))] = (lic.strip(), repo.strip())

def find_dir(name, ver):
    for d in REG.iterdir():
        c = d / f"{name}-{ver}"
        if c.is_dir():
            return c
    sys.exit(f"見つからない: {name}-{ver}")

parts = [
    "壁紙ランチャーが使っている他の人のソフトウェアと、そのライセンス",
    "=" * 60,
    "",
    "この exe は次の部品を使っています(作る時だけ使う物も、念のため含めています)。どれも MIT ライセンス(または MIT と他の選択式)で、",
    "ここでは MIT ライセンスを選んで、その条件(著作権表示とライセンス文を同梱すること)に従って載せています。",
    "",
    "- Rust 標準ライブラリ (The Rust Project Developers) — MIT OR Apache-2.0 — https://github.com/rust-lang/rust",
]
for (name, ver), (lic, repo) in sorted(crates.items()):
    parts.append(f"- {name} {ver} — {lic} — {repo}")
parts += [
    "- mingw-w64 の実行時ライブラリの一部(起動処理。exe に静的に入っています)— 主にパブリックドメイン/ZPL — https://www.mingw-w64.org/",
    "",
]
# Rust 標準ライブラリ
parts += ["", "-" * 60, "Rust 標準ライブラリ", "Copyright (c) The Rust Project Developers", "", (RUST_LIC / "MIT.txt").read_text(encoding="utf-8").strip(), ""]
for (name, ver), _ in sorted(crates.items()):
    d = find_dir(name, ver)
    f = next((d / n for n in ("LICENSE-MIT", "license-mit", "LICENSE") if (d / n).exists()), None)
    if f is None:
        sys.exit(f"MIT のライセンス文が無い: {d}")
    parts += ["", "-" * 60, f"{name} {ver}", "", f.read_text(encoding="utf-8").strip(), ""]
text = "\n".join(parts) + "\n"
dst = ROOT / "dist-files" / "THIRD_PARTY_LICENSES.txt"
dst.parent.mkdir(exist_ok=True)
dst.write_text(text, encoding="utf-8-sig", newline="\r\n")
print(f"書いた: {dst}({len(crates)} 個の部品)")
