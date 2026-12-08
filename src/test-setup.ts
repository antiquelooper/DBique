// Loaded before every test file by `pnpm test` (`node --import`).
import { registerHooks } from "node:module";

// The app's modules import each other without extensions and read browser globals; Node does neither.
registerHooks({
  resolve(specifier, context, next) {
    try {
      return next(specifier, context);
    } catch (e) {
      if (!specifier.startsWith(".")) throw e;
      for (const suffix of [".ts", "/index.ts"]) {
        try {
          return next(specifier + suffix, context);
        } catch {}
      }
      throw e;
    }
  },
});
Object.assign(globalThis, {
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  document: { documentElement: {} },
});
