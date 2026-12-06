import { useEffect, useState } from "react";
import { colorize } from "../monaco";

/**
 * The statements a review dialog is about to run, colored like the editor. Plain text until
 * Monaco has tokenized it, and stays plain if it cannot.
 */
export function CodePreview({
  text,
  language,
}: {
  text: string;
  language: string;
}) {
  const [html, setHtml] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setHtml(null);
    colorize(text, language).then(
      (h) => live && setHtml(h),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [text, language]);
  return html === null ? (
    <pre className="edit-preview">{text}</pre>
  ) : (
    <pre
      className="edit-preview"
      // biome-ignore lint/security/noDangerouslySetInnerHtml: Monaco's colorizer escapes the text; it only adds token spans.
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
