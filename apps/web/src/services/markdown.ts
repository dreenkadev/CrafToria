import DOMPurify from 'dompurify';

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function safeInlineFormat(raw: string): string {
  let out = escapeHtml(raw);
  out = out.replace(/`([^`\n]+)`/g, '<code>$1</code>');
  out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  out = out.replace(/\*([^*]+)\*/g, '<em>$1</em>');
  out = out.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_m, label, url) => {
    return `<a href="${url}" target="_blank" rel="noopener noreferrer">${label}</a>`;
  });
  return out;
}

/**
 * Render LLM markdown, tool summaries, and `<<<CRAFTORIA_UNTRUSTED_CONTENT ...>>>` blocks
 * safely into HTML, passing the result unconditionally through DOMPurify (`H2`, `I10`).
 */
export function renderSafeMarkdown(raw: string): string {
  const input = String(raw || '');
  const sections = splitUntrustedBlocks(input);
  const htmlParts = sections.map((sec) => {
    if (sec.untrusted) {
      return `<div class="untrusted-block"><div class="untrusted-label">Untrusted External Content (${escapeHtml(sec.source || 'external')})</div><pre>${escapeHtml(sec.content)}</pre></div>`;
    }
    return renderMarkdownSegment(sec.content);
  });

  const combined = htmlParts.join('\n');
  return DOMPurify.sanitize(combined, {
    ALLOWED_TAGS: [
      'p',
      'br',
      'pre',
      'code',
      'strong',
      'em',
      'ul',
      'ol',
      'li',
      'h1',
      'h2',
      'h3',
      'h4',
      'blockquote',
      'a',
      'div',
    ],
    ALLOWED_ATTR: ['href', 'target', 'rel', 'class'],
    FORBID_ATTR: ['style', 'onerror', 'onload', 'onclick'],
  });
}

function splitUntrustedBlocks(
  raw: string,
): Array<{ untrusted: boolean; source?: string; content: string }> {
  const regex =
    /<<<CRAFTORIA_UNTRUSTED_CONTENT\s+([^>]*)>>>([\s\S]*?)<<<END_CRAFTORIA_UNTRUSTED_CONTENT>>>/g;
  const parts: Array<{ untrusted: boolean; source?: string; content: string }> = [];
  let lastIdx = 0;
  for (const m of raw.matchAll(regex)) {
    const idx = m.index ?? 0;
    if (idx > lastIdx) {
      parts.push({ untrusted: false, content: raw.slice(lastIdx, idx) });
    }
    const attrs = m[1] || '';
    const srcMatch = /source="([^"]+)"/.exec(attrs);
    parts.push({
      untrusted: true,
      source: srcMatch ? srcMatch[1] : 'external',
      content: (m[2] || '').trim(),
    });
    lastIdx = idx + m[0].length;
  }
  if (lastIdx < raw.length) {
    parts.push({ untrusted: false, content: raw.slice(lastIdx) });
  }
  return parts;
}

function renderMarkdownSegment(segment: string): string {
  const lines = segment.split(/\r?\n/);
  const out: string[] = [];
  let inCode = false;
  let codeBuf: string[] = [];
  let inList = false;

  const flushList = () => {
    if (inList) {
      out.push('</ul>');
      inList = false;
    }
  };

  for (const line of lines) {
    if (line.trim().startsWith('```')) {
      flushList();
      if (!inCode) {
        inCode = true;
        codeBuf = [];
      } else {
        out.push(`<pre><code>${escapeHtml(codeBuf.join('\n'))}</code></pre>`);
        inCode = false;
        codeBuf = [];
      }
      continue;
    }

    if (inCode) {
      codeBuf.push(line);
      continue;
    }

    const trimmed = line.trim();
    if (!trimmed) {
      flushList();
      continue;
    }

    if (trimmed.startsWith('### ')) {
      flushList();
      out.push(`<h3>${safeInlineFormat(trimmed.slice(4))}</h3>`);
    } else if (trimmed.startsWith('## ')) {
      flushList();
      out.push(`<h2>${safeInlineFormat(trimmed.slice(3))}</h2>`);
    } else if (trimmed.startsWith('# ')) {
      flushList();
      out.push(`<h1>${safeInlineFormat(trimmed.slice(2))}</h1>`);
    } else if (trimmed.startsWith('> ')) {
      flushList();
      out.push(`<blockquote>${safeInlineFormat(trimmed.slice(2))}</blockquote>`);
    } else if (trimmed.startsWith('- ') || trimmed.startsWith('* ')) {
      if (!inList) {
        out.push('<ul>');
        inList = true;
      }
      out.push(`<li>${safeInlineFormat(trimmed.slice(2))}</li>`);
    } else {
      flushList();
      out.push(`<p>${safeInlineFormat(line)}</p>`);
    }
  }

  flushList();
  if (inCode) {
    out.push(`<pre><code>${escapeHtml(codeBuf.join('\n'))}</code></pre>`);
  }
  return out.join('\n');
}
