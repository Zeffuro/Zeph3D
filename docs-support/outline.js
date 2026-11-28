(() => {
    const article = document.querySelector("main");
    const headings = Array.from(article?.querySelectorAll("h2, h3") ?? []);
    if (headings.length < 2) return;

    const outline = document.createElement("nav");
    outline.className = "page-outline";
    outline.setAttribute("aria-label", "On this page");
    const label = document.createElement("strong");
    label.textContent = "On this page";
    outline.append(label);
    const items = document.createElement("ul");
    for (const heading of headings) {
        if (!heading.id) continue;
        const row = document.createElement("li");
        if (heading.tagName === "H3") row.className = "outline-indent";
        const link = document.createElement("a");
        link.href = `#${heading.id}`;
        link.textContent = heading.textContent;
        row.append(link);
        items.append(row);
    }
    if (items.children.length === 0) return;
    outline.append(items);
    const title = article.querySelector("h1");
    if (title) title.after(outline);
})();
