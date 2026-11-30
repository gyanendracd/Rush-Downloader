// Tooltips, for the whole app, from one place. Nothing asks for one: this
// layer watches what the pointer rests on (or the keyboard reaches) and says,
// in a small pane of the app's own glass, what that thing is:
//
// - anything with a `title` (or `data-tip`): what the title says. The
//   system's own grey tooltip never shows, as the title is held back while
//   the pointer is over the element and put back when it leaves;
// - a control that shows a mark and no words (an icon button, a nav item in
//   the narrow sidebar): its name, from its `aria-label` or its hidden text;
// - text cut short with "…": the whole of it.
//
// So a new button gets its tooltip by having a `title` or an `aria-label`,
// which it needs anyway, and nothing here has to be told about it.

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

/** How long the pointer rests before the first tooltip shows. */
const SHOW_AFTER = 420;
/** After one was shown, the next shows at once for this long: moving along
 *  a row of buttons reads them one after another. */
const WARM_FOR = 700;
/** Room kept between a tooltip and what it speaks of, and the window's edge. */
const GAP = 8;

/** The controls that say their name when they show no words. */
const CONTROLS = "button, a[href], summary, [role=button], [role=tab], [role=switch], [role=radio], [role=checkbox], [role=menuitem], [role=option]";

/** Titles held back while the pointer is over their element. */
const held = new Map<HTMLElement, string>();

/** Holds back the titles from an element up, so the system's tooltip does not show beside ours. */
function holdTitles(from: HTMLElement) {
  for (let el: HTMLElement | null = from; el && el !== document.body; el = el.parentElement) {
    const title = el.getAttribute("title");
    if (title != null) {
      held.set(el, title);
      el.removeAttribute("title");
    }
  }
}

/** Puts every held title back, unless its element got a new one meanwhile. */
function giveTitlesBack() {
  for (const [el, title] of held) {
    if (el.isConnected && !el.hasAttribute("title")) el.setAttribute("title", title);
  }
  held.clear();
}

/** Text that is cut short where it stands ("holiday-20…"). */
function cutShort(el: HTMLElement): boolean {
  if (el.scrollWidth <= el.clientWidth + 1) return false;
  const style = getComputedStyle(el);
  return style.textOverflow === "ellipsis" && style.overflowX !== "visible";
}

/** What an element says when pointed at, and which element says it: the
 *  nearest one, from where the pointer is, that has something to say. */
function tipOf(from: EventTarget | null): { el: HTMLElement; text: string } | null {
  if (!(from instanceof Element)) return null;
  let depth = 0;
  for (let el = from instanceof HTMLElement ? from : from.parentElement; el && el !== document.body; el = el.parentElement, depth++) {
    const said = held.get(el) ?? el.getAttribute("title") ?? el.dataset.tip;
    if (said != null) {
      // An empty title is a way to say: nothing here.
      const text = said.trim();
      return text ? { el, text } : null;
    }
    if (el.matches(CONTROLS)) {
      // A mark alone: the control's name. One that shows words needs none.
      if (el.innerText.trim() === "") {
        const name = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim();
        if (name) return { el, text: name };
      }
    } else if (depth < 3 && el.childElementCount <= 2 && cutShort(el)) {
      const whole = el.innerText.replace(/\s+/g, " ").trim();
      if (whole) return { el, text: whole };
    }
  }
  return null;
}

interface Shown {
  el: HTMLElement;
  text: string;
}

export function Tooltips() {
  const [shown, setShown] = useState<Shown | null>(null);
  const [place, setPlace] = useState<{ left: number; top: number; side: "above" | "below" } | null>(null);
  const pane = useRef<HTMLDivElement>(null);
  /** What the pointer or the keyboard is on now, shown yet or not. */
  const over = useRef<Shown | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const lastShown = useRef(0);
  /** Set by a press: nothing shows again until the pointer leaves that element. */
  const quiet = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const hide = () => {
      window.clearTimeout(timer.current);
      setShown((was) => {
        if (was) lastShown.current = performance.now();
        return null;
      });
    };
    const leave = () => {
      hide();
      over.current = null;
      giveTitlesBack();
    };
    const enter = (found: Shown, hold: boolean) => {
      over.current = found;
      if (hold) holdTitles(found.el);
      window.clearTimeout(timer.current);
      const warm = performance.now() - lastShown.current < WARM_FOR;
      timer.current = window.setTimeout(() => setShown(found), warm ? 0 : SHOW_AFTER);
    };

    const onOver = (e: PointerEvent) => {
      if (e.pointerType === "touch") return;
      const found = tipOf(e.target);
      if (quiet.current && (!found || found.el !== quiet.current)) quiet.current = null;
      if (found && over.current && found.el === over.current.el && found.text === over.current.text) return;
      leave();
      if (found && found.el !== quiet.current) enter(found, true);
    };
    const onPress = () => {
      quiet.current = over.current?.el ?? null;
      hide();
    };
    const onFocus = (e: FocusEvent) => {
      // Reached with the keyboard only: a click's focus needs no telling.
      if (!(e.target instanceof HTMLElement) || !e.target.matches(":focus-visible")) return;
      const found = tipOf(e.target);
      if (found && found.el === e.target) {
        leave();
        // The title stays where it is: a screen reader reads it on focus.
        enter(found, false);
      }
    };
    const onLeaveWindow = (e: PointerEvent) => {
      if (!e.relatedTarget) leave();
    };

    document.addEventListener("pointerover", onOver);
    document.addEventListener("pointerout", onLeaveWindow);
    document.addEventListener("pointerdown", onPress, true);
    document.addEventListener("keydown", hide, true);
    document.addEventListener("focusin", onFocus);
    document.addEventListener("focusout", leave);
    document.addEventListener("scroll", hide, true);
    window.addEventListener("blur", leave);
    window.addEventListener("resize", hide);
    return () => {
      leave();
      document.removeEventListener("pointerover", onOver);
      document.removeEventListener("pointerout", onLeaveWindow);
      document.removeEventListener("pointerdown", onPress, true);
      document.removeEventListener("keydown", hide, true);
      document.removeEventListener("focusin", onFocus);
      document.removeEventListener("focusout", leave);
      document.removeEventListener("scroll", hide, true);
      window.removeEventListener("blur", leave);
      window.removeEventListener("resize", hide);
    };
  }, []);

  // What it speaks of may go away under it (a row removed, a dialog closed).
  useEffect(() => {
    if (!shown) return;
    const watch = window.setInterval(() => {
      if (!shown.el.isConnected) {
        over.current = null;
        giveTitlesBack();
        setShown(null);
      }
    }, 250);
    return () => window.clearInterval(watch);
  }, [shown]);

  // Over what it speaks of and centred on it; under it when there is no
  // room above; never past the window's edge.
  useLayoutEffect(() => {
    const el = pane.current;
    if (!shown || !el) {
      setPlace(null);
      return;
    }
    const at = shown.el.getBoundingClientRect();
    const width = el.offsetWidth;
    const height = el.offsetHeight;
    const above = at.top - GAP - height >= GAP;
    const left = Math.max(GAP, Math.min(at.left + at.width / 2 - width / 2, window.innerWidth - width - GAP));
    const top = above ? at.top - GAP - height : Math.min(at.bottom + GAP, window.innerHeight - height - GAP);
    setPlace({ left: Math.round(left), top: Math.round(top), side: above ? "above" : "below" });
  }, [shown]);

  if (!shown) return null;
  return createPortal(
    <div
      ref={pane}
      className={`tip${place ? " is-placed" : ""}`}
      role="tooltip"
      data-side={place?.side}
      style={place ? { left: place.left, top: place.top } : { left: 0, top: 0, visibility: "hidden" }}
    >
      {shown.text}
    </div>,
    document.body,
  );
}
