"""Prepares the terms for the installer: terms.py <target folder>. Joins the hard line breaks, the window wraps itself."""
import pathlib, re, sys

target = pathlib.Path(sys.argv[1])
target.mkdir(parents=True, exist_ok=True)
for file in (pathlib.Path(__file__).parents[2] / "web/privacy").glob("*.txt"):
    text = re.sub(r"^.*\n=+\n+", "", file.read_text("utf-8"))
    text = re.sub(r"(?<=\S)\n(?!\n|- |https:)[ ]*(?=\S)", " ", text)
    (target / file.name).write_text(text, "utf-8")
