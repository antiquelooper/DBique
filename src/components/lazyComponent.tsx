import { type ComponentType, lazy, Suspense } from "react";

/**
 * A component whose code loads when it first renders, not with the app. It waits in its own
 * Suspense showing nothing, so the screen around it stays as it is meanwhile.
 */
export function lazyComponent<P extends object>(
  load: () => Promise<ComponentType<P>>,
) {
  const Lazy = lazy(async () => ({ default: await load() }));
  return (props: P) => (
    <Suspense fallback={null}>
      <Lazy {...props} />
    </Suspense>
  );
}
