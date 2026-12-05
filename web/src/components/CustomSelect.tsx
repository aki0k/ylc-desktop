import { useEffect, useId, useRef, useState } from "react";

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
  sub?: string;
}

export interface CustomSelectProps<T extends string = string> {
  value: T;
  options: readonly SelectOption<T>[];
  onChange: (next: T) => void;
  ariaLabel?: string;
  id?: string;
  disabled?: boolean;
}

export const CustomSelect = <T extends string = string>({
  value,
  options,
  onChange,
  ariaLabel,
  id,
  disabled = false,
}: CustomSelectProps<T>) => {
  const [open, setOpen] = useState(false);
  const [activeIdx, setActiveIdx] = useState(() =>
    Math.max(0, options.findIndex((o) => o.value === value)),
  );
  const rootRef = useRef<HTMLDivElement>(null);
  const listId = useId();

  const selected = options.find((o) => o.value === value) ?? options[0];

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const commit = (next: T) => {
    onChange(next);
    setOpen(false);
  };

  return (
    <div className={`uisel${open ? " open" : ""}`} ref={rootRef}>
      <button
        id={id}
        type="button"
        className="uisel-btn"
        disabled={disabled}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-label={ariaLabel}
        onClick={() => {
          setActiveIdx(Math.max(0, options.findIndex((o) => o.value === value)));
          setOpen((prev) => !prev);
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            if (!open) {
              setOpen(true);
              return;
            }
            const delta = e.key === "ArrowDown" ? 1 : -1;
            setActiveIdx((i) => (i + delta + options.length) % options.length);
          } else if ((e.key === "Enter" || e.key === " ") && open) {
            e.preventDefault();
            const chosen = options[activeIdx];
            if (chosen) commit(chosen.value);
          }
        }}
      >
        <span className="uisel-val">
          <span className="uisel-main">{selected?.label ?? ""}</span>
          {selected?.sub ? <span className="uisel-sub">{selected.sub}</span> : null}
        </span>
        <svg className="uisel-chev" viewBox="0 0 24 24" aria-hidden="true">
          <path
            d="M6.5 9.5 12 15l5.5-5.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="2.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      </button>
      {open ? (
        <ul id={listId} className="uisel-list" role="listbox">
          {options.map((opt, idx) => {
            const isSelected = opt.value === value;
            return (
              <li
                key={opt.value}
                role="option"
                aria-selected={isSelected}
                className={`uisel-opt${idx === activeIdx ? " active" : ""}`}
                onMouseEnter={() => setActiveIdx(idx)}
                onClick={() => commit(opt.value)}
              >
                <span className="uisel-main">{opt.label}</span>
                {opt.sub ? <span className="uisel-sub">{opt.sub}</span> : null}
                <svg className="uisel-check" viewBox="0 0 24 24" aria-hidden="true">
                  <path
                    d="M5 12.5 10 17.5 19 7.5"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="3"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
};
