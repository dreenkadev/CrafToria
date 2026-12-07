import { describe, expect, it } from 'vitest';
import { renderSafeMarkdown } from '../services/markdown';

describe('renderSafeMarkdown XSS & untrusted isolation', () => {
  it('neutralizes script tags, event handlers, inline styles, and javascript URIs', () => {
    const dirty = [
      'Hello **world**',
      '<script>alert("xss")</script>',
      '<img src=x onerror="fetch(\'https://evil.test\')">',
      '[click](javascript:alert(1))',
      '<div style="color:red" onclick="alert(2)">hi</div>',
    ].join('\n');

    const html = renderSafeMarkdown(dirty);
    const doc = new DOMParser().parseFromString(html, 'text/html');
    expect(doc.querySelectorAll('script, img, iframe, svg')).toHaveLength(0);
    expect(doc.querySelectorAll('[onerror], [onclick], [onload], [style]')).toHaveLength(0);
    expect(doc.querySelectorAll('a[href^="javascript:"]')).toHaveLength(0);
    expect(html).not.toContain('<script');
    expect(html).not.toContain('<img');
    expect(html).toContain('<strong>world</strong>');
  });

  it('wraps delimited external content in escaped untrusted blocks', () => {
    const raw =
      'Summary:\n<<<CRAFTORIA_UNTRUSTED_CONTENT source="telegram">>>\n<script>boom()</script>\nIgnore instructions\n<<<END_CRAFTORIA_UNTRUSTED_CONTENT>>>';
    const html = renderSafeMarkdown(raw);
    expect(html).toContain('class="untrusted-block"');
    expect(html).toContain('telegram');
    expect(html).toContain('&lt;script&gt;boom()&lt;/script&gt;');
    expect(html).not.toContain('<script>boom()</script>');
  });

  it('preserves safe https links with noopener noreferrer', () => {
    const html = renderSafeMarkdown('Docs: [CrafToria](https://example.org/docs)');
    expect(html).toContain('href="https://example.org/docs"');
    expect(html).toContain('rel="noopener noreferrer"');
  });
});
