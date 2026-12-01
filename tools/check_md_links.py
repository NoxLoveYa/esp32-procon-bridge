"""Check the relative links in every Markdown file of the repository.

    python -I tools/check_md_links.py [--root DIR]

For each `[text](target)` and `<target>` link that is not an URL (http, https, mailto), the file it points to
must exist, and a `#fragment` must match a heading of the target file (GitHub's slug rules) or an explicit
`<a id="...">`. Links inside code fences and inline code are skipped. Prints one line per broken link and exits 1
when there is any; prints a count and exits 0 otherwise. Standard library only.
"""

import os
import re
import sys
from urllib.parse import unquote

SKIP_DIRS = {".git", ".pio", "node_modules", "target", "dist", ".venv", "venv", ".pytest_cache", "managed_components", "gen"}
LINK = re.compile(r"(?<!\!)\[(?:[^\]\\]|\\.)*\]\(\s*<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\s*\)|!\[(?:[^\]\\]|\\.)*\]\(\s*<?([^)\s>]+)>?")
REF_DEF = re.compile(r"^\s{0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s+.*)?$")
HEADING = re.compile(r"^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$")
HTML_ID = re.compile(r"""<a\s+[^>]*(?:id|name)=["']([^"']+)["']""")
URL = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")


def slug(heading: str) -> str:
    """GitHub's anchor for a heading: lowercase, markup and punctuation dropped, spaces to hyphens."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", heading)  # links keep their text
    text = text.replace("`", "").replace("*", "").strip().lower()
    text = re.sub(r"[^\w\- ]", "", text, flags=re.UNICODE)
    return text.replace(" ", "-")


def strip_code(lines):
    """Yield (line number, text) for lines outside code fences, with inline code spans blanked."""
    fence = None
    for number, line in enumerate(lines, 1):
        stripped = line.lstrip()
        if fence is None and (stripped.startswith("```") or stripped.startswith("~~~")):
            fence = stripped[:3]
            continue
        if fence is not None:
            if stripped.startswith(fence):
                fence = None
            continue
        yield number, re.sub(r"`[^`]*`", "``", line)


def anchors_of(path, cache):
    if path in cache:
        return cache[path]
    found = set()
    seen = {}
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        cache[path] = found
        return found
    for _, line in strip_code(lines):
        m = HEADING.match(line)
        if m:
            base = slug(m.group(2))
            count = seen.get(base, 0)
            seen[base] = count + 1
            found.add(base if count == 0 else f"{base}-{count}")
        found.update(HTML_ID.findall(line))
    cache[path] = found
    return found


def markdown_files(root):
    for folder, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        for name in sorted(files):
            if name.endswith(".md"):
                yield os.path.join(folder, name)


def main(argv):
    root = os.getcwd()
    if "--root" in argv:
        root = argv[argv.index("--root") + 1]
    root = os.path.abspath(root)
    cache = {}
    broken = []
    checked = 0
    for path in markdown_files(root):
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
        for number, line in strip_code(lines):
            targets = [m.group(1) or m.group(2) for m in LINK.finditer(line)]
            ref = REF_DEF.match(line)
            if ref:
                targets.append(ref.group(1))
            for target in targets:
                if URL.match(target):
                    continue
                checked += 1
                file_part, _, fragment = target.partition("#")
                file_part = unquote(file_part)
                if file_part == "":
                    resolved = path
                else:
                    base = root if file_part.startswith("/") else os.path.dirname(path)
                    resolved = os.path.normpath(os.path.join(base, file_part.lstrip("/")))
                rel = os.path.relpath(path, root)
                if not os.path.exists(resolved):
                    broken.append(f"{rel}:{number}: {target}: no such file")
                elif fragment and resolved.endswith(".md"):
                    if unquote(fragment).lower() not in anchors_of(resolved, cache):
                        broken.append(f"{rel}:{number}: {target}: no heading #{fragment}")
    for line in broken:
        print(line)
    print(f"{checked} relative links checked, {len(broken)} broken")
    return 1 if broken else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
