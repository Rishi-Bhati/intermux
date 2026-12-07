/**
 * A small, deliberately boring markdown renderer for newsletters.
 * Raw HTML is escaped first, so a post can never introduce a tag. Links are
 * limited to http(s) and mailto, and everything is rendered inline-safe.
 */

function escapeHtml(input: string): string {
  return input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function inline(text: string): string {
  let out = escapeHtml(text);

  // Code spans first so their contents are not touched by emphasis.
  const codes: string[] = [];
  out = out.replace(/`([^`]+)`/g, (_m, code: string) => {
    codes.push(code);
    return `\u0000${codes.length - 1}\u0000`;
  });

  out = out.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, label: string, href: string) => {
    const safe = /^(https?:\/\/|mailto:)/i.test(href) ? href : null;
    if (!safe) return label;
    return `<a href="${safe.replace(/"/g, "%22")}" style="color:#3a5aff;text-decoration:underline">${label}</a>`;
  });

  out = out.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/(^|[^*])\*([^*\n]+)\*/g, "$1<em>$2</em>");
  out = out.replace(/~~([^~]+)~~/g, "<s>$1</s>");

  out = out.replace(/\u0000(\d+)\u0000/g, (_m, i: string) => {
    const code = codes[Number(i)] ?? "";
    return `<code style="font-family:ui-monospace,Menlo,monospace;font-size:13px;background:#f2f3f5;padding:1px 4px;border-radius:3px">${code}</code>`;
  });

  return out;
}

const P = 'style="margin:0 0 16px;font-size:16px;line-height:1.62;color:#24262b"';
const H = 'style="margin:32px 0 12px;font-size:20px;line-height:1.3;color:#0c0d0e;font-weight:600"';

export function renderMarkdown(markdown: string): string {
  const lines = markdown.replace(/\r\n?/g, "\n").split("\n");
  const blocks: string[] = [];
  let paragraph: string[] = [];
  let list: { ordered: boolean; items: string[] } | null = null;

  const flushParagraph = () => {
    if (!paragraph.length) return;
    blocks.push(`<p ${P}>${inline(paragraph.join(" "))}</p>`);
    paragraph = [];
  };
  const flushList = () => {
    if (!list) return;
    const tag = list.ordered ? "ol" : "ul";
    const items = list.items
      .map((item) => `<li style="margin:0 0 8px">${inline(item)}</li>`)
      .join("");
    blocks.push(
      `<${tag} style="margin:0 0 18px;padding-left:22px;font-size:16px;line-height:1.6;color:#24262b">${items}</${tag}>`,
    );
    list = null;
  };

  for (const raw of lines) {
    const line = raw.trimEnd();
    if (!line.trim()) {
      flushParagraph();
      flushList();
      continue;
    }

    const heading = /^(#{1,3})\s+(.*)$/.exec(line);
    if (heading) {
      flushParagraph();
      flushList();
      const level = heading[1]!.length + 1; // h2..h4: the email has its own h1 wordmark
      const size = level === 2 ? "24px" : level === 3 ? "20px" : "17px";
      blocks.push(`<h${level} style="${H.replace("20px", size)}">${inline(heading[2]!)}</h${level}>`);
      continue;
    }

    if (/^(-{3,}|\*{3,})$/.test(line.trim())) {
      flushParagraph();
      flushList();
      blocks.push('<hr style="border:0;border-top:1px solid #e3e4e7;margin:28px 0" />');
      continue;
    }

    const quote = /^>\s?(.*)$/.exec(line);
    if (quote) {
      flushParagraph();
      flushList();
      blocks.push(
        `<blockquote style="margin:0 0 18px;padding:2px 0 2px 16px;border-left:3px solid #3a5aff;color:#4a4d55">${inline(
          quote[1]!,
        )}</blockquote>`,
      );
      continue;
    }

    const ul = /^[-*+]\s+(.*)$/.exec(line);
    const ol = /^\d+[.)]\s+(.*)$/.exec(line);
    if (ul || ol) {
      flushParagraph();
      const ordered = Boolean(ol);
      if (!list || list.ordered !== ordered) {
        flushList();
        list = { ordered, items: [] };
      }
      list.items.push((ul?.[1] ?? ol?.[1] ?? "").trim());
      continue;
    }

    if (list) {
      // A wrapped list item continues on the next line.
      list.items[list.items.length - 1] += ` ${line.trim()}`;
      continue;
    }

    paragraph.push(line.trim());
  }

  flushParagraph();
  flushList();
  return blocks.join("\n");
}

/** Plain text alternative, generated from the same source. */
export function renderText(markdown: string): string {
  return markdown
    .replace(/\r\n?/g, "\n")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, "$1 ($2)")
    .replace(/[*_~`]/g, "")
    .replace(/^[-*+]\s+/gm, "- ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** A short, safe version of a subject or preview line: no CR/LF, no markup. */
export function oneLine(input: string, max = 200): string {
  return input
    .replace(/[\r\n\t]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, max);
}
