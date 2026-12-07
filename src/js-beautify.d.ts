// The JavaScript beautifier alone (src/lib/format.ts): the package's main entry also bundles the
// HTML and CSS ones. @types/js-beautify types only that main entry.
declare module "js-beautify/js/src/javascript/index.js" {
  import type { JSBeautifyOptions } from "js-beautify";

  const js: (source: string, options?: JSBeautifyOptions) => string;
  export default js;
}
