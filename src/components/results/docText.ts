import { relaxed } from "../menus/mongoQuery";

/** `f` of a document, kept per document object: a document that did not change is not printed again. */
function perDoc(f: (doc: unknown) => string) {
  const kept = new WeakMap<object, string>();
  return (doc: unknown): string => {
    let text = kept.get(doc as object);
    if (text === undefined) {
      text = f(doc);
      kept.set(doc as object, text);
    }
    return text;
  };
}

/** What Find searches in a document: its relaxed JSON on one line, lowercased. */
export const docFindText = perDoc((doc) =>
  JSON.stringify(relaxed(doc)).toLowerCase(),
);

/** A document as an element of the JSON view's array: relaxed JSON, indented one level. */
export const docJsonText = perDoc((doc) =>
  JSON.stringify(relaxed(doc), null, 2).replace(/^/gm, "  "),
);
