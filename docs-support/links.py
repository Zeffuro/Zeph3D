import json
import os
import posixpath
import re
import sys
from urllib.parse import quote

from build import CRATES


def render_links(context, items):
    repo = context["config"]["output"]["html"]["git-repository-url"].rstrip("/")
    ref = quote(os.environ.get("ZEPH_DOCS_SOURCE_REF", "main"), safe="")

    def source_link(match):
        path, fragment = match.groups()
        return f"]({repo}/blob/{ref}/{posixpath.normpath(path)}{fragment or ''})"

    for item in items:
        chapter = item.get("Chapter")
        if chapter is None:
            continue
        content = chapter["content"]
        parts = re.split(r"(^`{3,}[^\n]*\n(?:.*?\n)?^`{3,}[^\n]*$)", content, flags=re.M | re.S)
        for index in range(0, len(parts), 2):
            parts[index] = re.sub(r"\]\(\.\./([^\s)#]+)(#[^\s)]+)?\)", source_link, parts[index])
            parts[index] = parts[index].replace("](README.md)", "](index.md)")
        content = "".join(parts)
        api = "\n".join(
            f"- [{crate} API](../{crate.replace('-', '_')}/index.html) for {label.lower()}."
            for crate, label in CRATES
        )
        chapter["content"] = content.replace("<!-- zeph:rust-api -->", api)
        render_links(context, chapter["sub_items"])


if __name__ == "__main__":
    if sys.argv[1:2] == ["supports"]:
        sys.exit(0 if sys.argv[2:] == ["html"] else 1)
    context, book = json.loads(sys.stdin.buffer.read())
    render_links(context, book["items"])
    sys.stdout.buffer.write(json.dumps(book, ensure_ascii=False).encode("utf-8"))
