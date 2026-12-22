#!/usr/bin/env python3
"""Keeps lang/*.po in step with the @tr() strings in the .slint files.

  tools/translations.py           add new strings, drop unused ones
  tools/translations.py --check   fail if a file is out of date, incomplete or
                                  has placeholders that do not match
  tools/translations.py --add LANG   start a new language
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STRING = r'"((?:[^"\\]|\\.)*)"'
TR = re.compile(r"@tr\(\s*(?:" + STRING + r"\s*=>\s*)?" + STRING + r"(?:\s*\|\s*" + STRING + r"\s*%)?")
HEADER = """msgid ""
msgstr ""
"Project-Id-Version: rusted-de\\n"
"Language: {lang}\\n"
"MIME-Version: 1.0\\n"
"Content-Type: text/plain; charset=UTF-8\\n"
"Content-Transfer-Encoding: 8bit\\n"
"""


def sources():
    """{(context, msgid, plural): [files]} in a stable order."""
    found = {}
    for path in sorted(ROOT.glob("crates/*/ui/*.slint")):
        text = re.sub(r"^\s*//.*$", "", path.read_text(), flags=re.M)
        for context, msgid, plural in TR.findall(text):
            files = found.setdefault((context, msgid, plural), [])
            name = str(path.relative_to(ROOT))
            if name not in files:
                files.append(name)
    return found


def read(path):
    """Header text and {(context, msgid, plural): [msgstr, ...]}."""
    entries, header = {}, None
    for block in re.split(r"\n\s*\n", path.read_text().strip()):
        fields, current = {}, None
        for line in block.splitlines():
            if line.startswith("#"):
                continue
            match = re.match(r'(msgctxt|msgid_plural|msgid|msgstr(?:\[\d+\])?)\s+(".*")$', line)
            if match:
                current = match[1]
                fields[current] = match[2][1:-1]
            elif line.startswith('"') and current:
                fields[current] += line[1:-1]
        if "msgid" not in fields:
            continue
        values = [fields[k] for k in sorted(fields) if k.startswith("msgstr")]
        if fields["msgid"] == "":
            header = values[0]
        else:
            entries[(fields.get("msgctxt", ""), fields["msgid"], fields.get("msgid_plural", ""))] = values
    return header, entries


def write(path, header, entries, found):
    if header is None:
        out = [HEADER.format(lang=path.stem)]
    else:
        lines = [f'"{part}\\n"' for part in header.split("\\n") if part]
        out = ['msgid ""\nmsgstr ""\n' + "\n".join(lines) + "\n"]
    for key, files in found.items():
        context, msgid, plural = key
        values = entries.get(key, [""])
        text = "#: " + " ".join(files) + "\n"
        text += f'msgctxt "{context}"\n' if context else ""
        text += f'msgid "{msgid}"\n'
        if plural:
            text += f'msgid_plural "{plural}"\n'
            text += "".join(f'msgstr[{i}] "{v}"\n' for i, v in enumerate(values))
        else:
            text += f'msgstr "{values[0]}"\n'
        out.append(text)
    path.write_text("\n".join(out))


def placeholders(text):
    names = re.findall(r"\{(\w*)\}", text)
    return sorted(str(i) if n == "" else n for i, n in enumerate(names))


def check(path, found):
    problems = []
    _, entries = read(path)
    for key in found:
        values = entries.get(key)
        if values is None:
            problems.append(f"missing: {key[1]!r}")
        elif not all(values):
            problems.append(f"untranslated: {key[1]!r}")
        elif any(placeholders(v) != placeholders(key[2] or key[1]) for v in values[-1:]):
            problems.append(f"placeholders differ: {key[1]!r}")
    problems += [f"unused: {key[1]!r}" for key in entries if key not in found]
    return problems


def main():
    found = sources()
    files = sorted((ROOT / "lang").glob("*.po"))
    if sys.argv[1:] == ["--check"]:
        failed = False
        for path in files:
            for problem in check(path, found):
                failed = True
                print(f"{path.name}: {problem}")
        print(f"{len(found)} strings, {len(files)} languages")
        sys.exit(failed)
    if len(sys.argv) == 3 and sys.argv[1] == "--add":
        files = [ROOT / "lang" / f"{sys.argv[2]}.po"]
        if files[0].exists():
            sys.exit(f"{files[0]} exists")
        write(files[0], None, {}, found)
        return
    if len(sys.argv) > 1:
        sys.exit(__doc__)
    for path in files:
        write(path, *read(path), found)


if __name__ == "__main__":
    main()
