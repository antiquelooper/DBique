// marked 4 ships no types; this covers the part DBique uses (src/lib/manual.ts).
declare module "marked" {
  export class Renderer {
    link(href: string | null, title: string | null, text: string): string;
    image(href: string | null, title: string | null, text: string): string;
  }
  export const marked: {
    parse(src: string, options?: { renderer?: Renderer }): string;
  };
}
