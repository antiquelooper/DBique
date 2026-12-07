/** A pause in wheel events this long (ms) ends a gesture; a touchpad swipe and its momentum send them closer. */
const GESTURE_GAP = 200;
/** At most one page turn this often (ms). */
const TURN_GAP = 600;

/**
 * Whether a wheel event at `now` turns the result page, given when the previous wheel event came
 * and when the page last turned. Only a new gesture that starts at the edge turns it: the gesture
 * that scrolled there, a touchpad's momentum included, does not.
 */
export const wheelTurnsPage = (
  now: number,
  lastWheel: number,
  turnedAt: number,
  atEdge: boolean,
): boolean =>
  atEdge && now - lastWheel >= GESTURE_GAP && now - turnedAt >= TURN_GAP;
