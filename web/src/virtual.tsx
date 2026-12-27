import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type HTMLAttributes,
  type MutableRefObject,
  type ReactNode,
  type RefObject,
} from "react";

// M15.2: lightweight list virtualization + keyboard cursor helpers.
// Keeps only the visible rows (plus overscan) in the DOM for large lists.

type VirtualOpts = {
  count: number;
  rowHeight: number;
  overscan?: number;
  scrollerRef: RefObject<HTMLDivElement | null>;
  anchorRef: RefObject<HTMLElement | null>;
  header?: number;
  deps?: unknown;
};

export function useVirtualRows({
  count,
  rowHeight,
  overscan = 12,
  scrollerRef,
  anchorRef,
  header = 30,
  deps,
}: VirtualOpts) {
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(640);
  const [offset, setOffset] = useState(0);
  const raf = useRef(0);

  const measure = useCallback(() => {
    const el = scrollerRef.current;
    if (!el) return;
    setViewport(el.clientHeight || 640);
    const a = anchorRef.current;
    if (a) {
      const sr = el.getBoundingClientRect();
      const ar = a.getBoundingClientRect();
      setOffset(ar.top - sr.top + el.scrollTop);
    } else {
      setOffset(0);
    }
  }, [scrollerRef, anchorRef]);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    const onScroll = () => {
      if (raf.current) return;
      raf.current = requestAnimationFrame(() => {
        raf.current = 0;
        setScrollTop(el.scrollTop);
      });
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    // The measured offset can change when rows/data mount or shrink.
    const t = window.setTimeout(measure, 0);
    measure();
    setScrollTop(el.scrollTop);
    return () => {
      window.clearTimeout(t);
      el.removeEventListener("scroll", onScroll);
      ro.disconnect();
      if (raf.current) {
        cancelAnimationFrame(raf.current);
        raf.current = 0;
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scrollerRef, anchorRef, measure, count, deps]);

  const visible = Math.ceil(viewport / rowHeight) + overscan * 2;
  const rel = Math.max(0, scrollTop - offset);
  const start = Math.max(0, Math.floor(rel / rowHeight) - overscan);
  const end = Math.min(count, start + visible);
  const padTop = start * rowHeight;
  const padBottom = Math.max(0, (count - end) * rowHeight);

  const scrollToIndex = useCallback(
    (i: number) => {
      const el = scrollerRef.current;
      if (!el) return;
      const a = anchorRef.current;
      let base = 0;
      if (a) {
        base = a.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop;
      }
      const top = base + i * rowHeight;
      const bottom = top + rowHeight;
      if (top < el.scrollTop + header) {
        el.scrollTop = Math.max(0, top - header);
      } else if (bottom > el.scrollTop + el.clientHeight) {
        el.scrollTop = bottom - el.clientHeight;
      }
    },
    [scrollerRef, anchorRef, rowHeight, header]
  );

  return { start, end, padTop, padBottom, scrollToIndex };
}

export type VirtualTableProps = {
  count: number;
  rowHeight?: number;
  colSpan: number;
  className?: string;
  wrapClassName?: string;
  wrapProps?: HTMLAttributes<HTMLDivElement> & Record<`data-${string}`, string | undefined>;
  beforeTable?: ReactNode;
  colgroup?: ReactNode;
  head: ReactNode;
  renderRow: (index: number, kbd: boolean) => ReactNode;
  cursor?: number | null;
  navBase?: number;
  deps?: unknown;
  scrollerRef?: RefObject<HTMLDivElement | null>;
  registerScrollRef?: MutableRefObject<((i: number) => void) | null>;
  headerOffset?: number;
  // When true, scrollerRef is attached to this table's own .tablewrap root
  // (used by Timeline List); otherwise it is expected to point at a parent
  // scroll container.
  attachScrollerRef?: boolean;
};

export function VirtualTable({
  count,
  rowHeight = 34,
  colSpan,
  className,
  wrapClassName,
  wrapProps,
  beforeTable,
  colgroup,
  head,
  renderRow,
  cursor,
  navBase = 0,
  deps,
  scrollerRef,
  registerScrollRef,
  headerOffset,
  attachScrollerRef,
}: VirtualTableProps) {
  const internalRef = useRef<HTMLDivElement>(null);
  const anchorRef = useRef<HTMLTableSectionElement>(null);
  const scroller = scrollerRef ?? internalRef;
  const [rowH, setRowH] = useState(rowHeight);

  useEffect(() => {
    setRowH(rowHeight);
  }, [rowHeight]);

  // Measure the real first data row so spacer math tracks CSS/scale changes.
  useEffect(() => {
    const tbody = anchorRef.current;
    if (!tbody) return;
    const measureRow = () => {
      const tr = tbody.querySelector("tr:not(.vpad)") as HTMLElement | null;
      if (!tr) return;
      const h = tr.getBoundingClientRect().height;
      if (h > 4) setRowH((prev) => (Math.abs(prev - h) > 0.6 ? h : prev));
    };
    measureRow();
    const ro = new ResizeObserver(measureRow);
    ro.observe(tbody);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [count, deps]);

  const { start, end, padTop, padBottom, scrollToIndex } = useVirtualRows({
    count,
    rowHeight: rowH,
    scrollerRef: scroller,
    anchorRef,
    deps,
    header: headerOffset,
  });

  useEffect(() => {
    if (!registerScrollRef) return;
    registerScrollRef.current = scrollToIndex;
    return () => {
      if (registerScrollRef.current === scrollToIndex) registerScrollRef.current = null;
    };
  }, [registerScrollRef, scrollToIndex]);

  const spacer = (h: number) =>
    h > 0 ? (
      <tr className="vpad" aria-hidden="true">
        <td colSpan={colSpan} style={{ height: h, padding: 0, border: 0 }} />
      </tr>
    ) : null;

  const rows = [];
  for (let i = start; i < end; i++) {
    rows.push(renderRow(i, cursor != null && cursor === navBase + i));
  }

  return (
    <div
      className={"tablewrap" + (wrapClassName ? " " + wrapClassName : "")}
      {...wrapProps}
      ref={scrollerRef ? (attachScrollerRef ? scrollerRef : undefined) : internalRef}
    >
      {beforeTable}
      <table className={"tbl" + (className ? " " + className : "")}>
        {colgroup}
        <thead>{head}</thead>
        <tbody ref={anchorRef}>
          {spacer(padTop)}
          {rows}
          {spacer(padBottom)}
        </tbody>
      </table>
    </div>
  );
}

export function useListNav(
  active: boolean,
  count: number,
  opts: {
    onActivate: (index: number) => void;
    scrollTo?: (index: number) => void;
    selectedIndex?: number;
    // True when the item at index maps to the currently selected file. Used
    // to keep a clicked row highlighted when several rows share one file.
    selectedItemMatches?: (index: number) => boolean;
    resetKey?: string;
    pageSize?: number;
    // When false, arrow/Page keys only move the cursor; Enter opens the row.
    autoOpen?: boolean;
    // When set, PageUp/PageDown scroll the list instead of moving the cursor.
    onPageScroll?: (dir: 1 | -1) => void;
  }
) {
  const [cursor, setCursor] = useState(-1);
  const cursorRef = useRef(-1);
  const countRef = useRef(count);
  countRef.current = count;
  const optsRef = useRef(opts);
  optsRef.current = opts;

  const setCursorIndex = useCallback((index: number) => {
    if (cursorRef.current === index) return;
    cursorRef.current = index;
    setCursor(index);
  }, []);

  useEffect(() => {
    setCursorIndex(-1);
  }, [active, opts.resetKey, setCursorIndex]);

  // Keep the keyboard cursor on the row selected by a click or another panel.
  // A negative selectedIndex means the current selection is not in this list,
  // so clear any stale cursor highlight instead of leaving a trace behind.
  useEffect(() => {
    if (!active) return;
    const sel = opts.selectedIndex;
    if (sel == null) return;
    // If the cursor is already on a row for the selected file (e.g. the user
    // clicked one of several rows sharing the same source file), keep it.
    const cur = cursorRef.current;
    if (
      cur >= 0 &&
      cur < countRef.current &&
      optsRef.current.selectedItemMatches?.(cur)
    ) {
      return;
    }
    if (sel >= 0 && sel < countRef.current) {
      setCursorIndex(sel);
    } else if (sel < 0) {
      setCursorIndex(-1);
    }
  }, [active, opts.selectedIndex, count, setCursorIndex]);

  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      const key = e.key;
      if (
        key !== "ArrowDown" &&
        key !== "ArrowUp" &&
        key !== "PageDown" &&
        key !== "PageUp" &&
        key !== "Home" &&
        key !== "End" &&
        key !== "Enter"
      )
        return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (
        t &&
        (t.tagName === "INPUT" ||
          t.tagName === "TEXTAREA" ||
          t.tagName === "SELECT" ||
          t.isContentEditable)
      ) {
        return;
      }
      if (document.querySelector(".modal-backdrop")) return;
      const n = countRef.current;
      if (n <= 0) return;
      if ((key === "PageDown" || key === "PageUp") && optsRef.current.onPageScroll) {
        e.preventDefault();
        optsRef.current.onPageScroll(key === "PageDown" ? 1 : -1);
        return;
      }
      // Keyboard navigation takes over the list: drop any leftover focus
      // ring on a row so only the cursor/selection stays highlighted.
      const ae = document.activeElement as HTMLElement | null;
      if (ae && ae !== document.body && ae.matches(".row, .triage-row")) {
        ae.blur();
      }
      const sel = optsRef.current.selectedIndex;
      const selValid = sel != null && sel >= 0 && sel < n;
      let idx = cursorRef.current;
      if (idx < 0 || idx >= n) idx = selValid ? (sel as number) : -1;
      if (key === "Enter") {
        // A focused button/link keeps its own Enter action.
        if (t && t.closest("button, a")) return;
        if (idx >= 0 && idx < n) {
          e.preventDefault();
          optsRef.current.onActivate(idx);
        }
        return;
      }
      e.preventDefault();
      let next: number;
      if (idx < 0) {
        next = key === "ArrowUp" || key === "PageUp" || key === "End" ? n - 1 : 0;
      } else {
        const page = Math.max(1, optsRef.current.pageSize ?? 10);
        if (key === "ArrowDown") next = Math.min(n - 1, idx + 1);
        else if (key === "ArrowUp") next = Math.max(0, idx - 1);
        else if (key === "PageDown") next = Math.min(n - 1, idx + page);
        else if (key === "PageUp") next = Math.max(0, idx - page);
        else if (key === "Home") next = 0;
        else next = n - 1;
      }
      const changed = next !== cursorRef.current;
      setCursorIndex(next);
      optsRef.current.scrollTo?.(next);
      // Arrow/Page navigation normally opens the row too, keeping the preview
      // and the highlighted selection in sync with the keyboard cursor. After
      // the user closes the preview, only Enter opens it again.
      if (changed && optsRef.current.autoOpen !== false) optsRef.current.onActivate(next);
    };
    // Capture phase: Enter reaches this handler before a focused row's own
    // Enter handler, so it always opens the keyboard cursor row.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active, setCursorIndex]);

  return { cursor, setCursor: setCursorIndex };
}
