// Small shared building blocks. Every screen uses these, so spacing, focus rings, error
// messages and states look and behave the same everywhere.

import {
  ButtonHTMLAttributes,
  KeyboardEvent,
  ComponentProps,
  ReactNode,
  SelectHTMLAttributes,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { ICONS, IconName } from "./icons";

export function Icon({ name, size = 20, label }: { name: IconName; size?: 16 | 20 | 24 | 32 | 48; label?: string }) {
  const C = ICONS[name];
  return (
    <C
      size={size}
      strokeWidth={1.75}
      aria-hidden={label ? undefined : true}
      aria-label={label}
      role={label ? "img" : undefined}
      focusable="false"
    />
  );
}

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  icon?: IconName;
  busy?: boolean;
  size?: "md" | "sm";
};

export function Button({ variant = "secondary", icon, busy, size = "md", children, className, disabled, ...rest }: ButtonProps) {
  return (
    <button
      type="button"
      {...rest}
      className={`btn btn-${variant} btn-${size} ${className ?? ""}`}
      disabled={disabled || busy}
      aria-busy={busy || undefined}
    >
      {busy ? <span className="spinner" aria-hidden /> : icon ? <Icon name={icon} size={size === "sm" ? 16 : 20} /> : null}
      {children && <span>{children}</span>}
    </button>
  );
}

type FieldProps = {
  label: string;
  hint?: ReactNode;
  error?: string | null;
  required?: boolean;
  children: (props: { id: string; "aria-describedby"?: string; "aria-invalid"?: boolean; required?: boolean }) => ReactNode;
};

/** Label above the control, hint and error below, all wired for screen readers. */
export function Field({ label, hint, error, required, children }: FieldProps) {
  const id = useId();
  const hintId = hint ? `${id}-hint` : undefined;
  const errId = error ? `${id}-err` : undefined;
  const describedBy = [hintId, errId].filter(Boolean).join(" ") || undefined;
  return (
    <div className={`field ${error ? "field-invalid" : ""}`}>
      <label htmlFor={id} className="field-label">
        {label}
        {required ? <span className="field-required" aria-hidden> (required)</span> : null}
      </label>
      {children({ id, "aria-describedby": describedBy, "aria-invalid": error ? true : undefined, required })}
      {hint && !error ? (
        <p id={hintId} className="field-hint">
          {hint}
        </p>
      ) : null}
      {error ? (
        <p id={errId} className="field-error">
          <Icon name="status-danger" size={16} />
          {error}
        </p>
      ) : null}
    </div>
  );
}

export function TextInput(props: ComponentProps<"input">) {
  return <input className="input" {...props} />;
}

export function PasswordInput(props: ComponentProps<"input">) {
  const [show, setShow] = useState(false);
  return (
    <div className="input-with-button">
      <input className="input" {...props} type={show ? "text" : "password"} />
      <button
        type="button"
        className="input-addon"
        onClick={() => setShow((s) => !s)}
        aria-label={show ? "Hide password" : "Show password"}
        aria-pressed={show}
      >
        <Icon name={show ? "hide-password" : "show-password"} size={16} />
      </button>
    </div>
  );
}

export function Select({ children, ...props }: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <div className="select-wrap">
      <select className="input select" {...props}>
        {children}
      </select>
      <span className="select-chevron" aria-hidden>
        <Icon name="expand" size={16} />
      </span>
    </div>
  );
}

export function Banner({ tone = "info", title, children, action }: { tone?: "info" | "success" | "warning" | "danger"; title?: string; children?: ReactNode; action?: ReactNode }) {
  const icon: IconName = tone === "success" ? "status-success" : tone === "warning" ? "status-warning" : tone === "danger" ? "status-danger" : "status-info";
  return (
    <div className={`banner banner-${tone}`} role={tone === "danger" || tone === "warning" ? "alert" : "status"}>
      <Icon name={icon} />
      <div className="banner-body">
        {title ? <p className="banner-title">{title}</p> : null}
        {children ? <div className="banner-text">{children}</div> : null}
      </div>
      {action}
    </div>
  );
}

export function Badge({ tone = "neutral", children }: { tone?: "neutral" | "success" | "warning" | "danger" | "info"; children: ReactNode }) {
  return <span className={`badge badge-${tone}`}>{children}</span>;
}

export function Card({ title, actions, children, className }: { title?: string; actions?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={`card ${className ?? ""}`}>
      {title || actions ? (
        <header className="card-header">
          {title ? <h2 className="card-title">{title}</h2> : <span />}
          {actions}
        </header>
      ) : null}
      {children}
    </section>
  );
}

export function EmptyState({ icon, title, children, action }: { icon: IconName; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      <span className="empty-icon">
        <Icon name={icon} size={32} />
      </span>
      <h3 className="empty-title">{title}</h3>
      {children ? <div className="empty-text">{children}</div> : null}
      {action}
    </div>
  );
}

export function Loading({ label = "Loading" }: { label?: string }) {
  return (
    <div className="loading" role="status">
      <span className="spinner" aria-hidden />
      <span>{label}…</span>
    </div>
  );
}

/**
 * Whether an event on a <dialog> belongs to that dialog and not to a dialog opened from inside it.
 * React passes `cancel`, `close` and key events up through its own tree, portals included, so
 * Escape in a nested dialog would otherwise close the one behind it as well.
 */
export function ownEvent(e: { target: EventTarget | null; currentTarget: EventTarget | null }): boolean {
  const t = e.target as (Element & { closest?: (s: string) => Element | null }) | null;
  if (!t) return false;
  if (t === e.currentTarget) return true;
  return typeof t.closest === "function" && t.closest("dialog") === e.currentTarget;
}

const FOCUSABLE = 'a[href], button, input:not([type="hidden"]), select, textarea, summary, [tabindex]:not([tabindex="-1"])';

/** Modal dialog built on the native <dialog> element: focus is trapped and Esc closes it. */
export function Dialog({ open, title, onClose, children, footer, size = "md" }: { open: boolean; title: string; onClose: () => void; children: ReactNode; footer?: ReactNode; size?: "sm" | "md" | "lg" }) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  // The control that opened the dialog, to give focus back to when it closes (Escape, Back, a
  // save) or is taken off the screen.
  const opener = useRef<HTMLElement | null>(null);
  // The <dialog> element itself, kept even while React detaches `ref` (StrictMode does so in development).
  const shown = useRef<HTMLDialogElement | null>(null);
  const giveBack = () => {
    const el = opener.current;
    const dlg = shown.current;
    requestAnimationFrame(() => {
      // Still showing (React re-running effects in development): keep focus where it is.
      if (dlg && dlg.isConnected && dlg.open) return;
      if (opener.current === el) opener.current = null;
      if (el && el.isConnected) el.focus();
    });
  };
  useEffect(() => giveBack, []);
  // Noted while rendering, before React's autoFocus moves focus into the dialog.
  const wasOpen = useRef(false);
  if (open && !wasOpen.current && typeof document !== "undefined") {
    const a = document.activeElement;
    if (a instanceof HTMLElement && a !== document.body && !ref.current?.contains(a)) opener.current = a;
  }
  wasOpen.current = open;
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    shown.current = d;
    if (open && !d.open) {
      d.showModal();
      // The browser focuses the first focusable element (the Close button). Move focus to the
      // field the dialog is for: one marked autoFocus / data-autofocus, else the first input.
      const want = d.querySelector<HTMLElement>("[data-autofocus], [autofocus]") ?? d.querySelector<HTMLElement>(".dialog-body input:not([type=hidden]):not([disabled]), .dialog-body select:not([disabled]), .dialog-body textarea:not([disabled])");
      want?.focus();
    }
    if (!open && d.open) {
      d.close();
      giveBack();
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Tab and Shift+Tab go round the dialog's own controls and never leave it. */
  const trap = (e: KeyboardEvent<HTMLDialogElement>) => {
    // Only this dialog's own keys: a dialog opened from inside it (in the DOM or through a portal)
    // has its own trap, and React passes its events up to this one too.
    if (e.key !== "Tab" || !ownEvent(e)) return;
    const all = [...e.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => !el.hasAttribute("disabled") && el.getClientRects().length > 0);
    if (!all.length) return e.preventDefault();
    const first = all[0]!;
    const last = all[all.length - 1]!;
    const at = document.activeElement;
    if (e.shiftKey && (at === first || !e.currentTarget.contains(at))) (e.preventDefault(), last.focus());
    else if (!e.shiftKey && (at === last || !e.currentTarget.contains(at))) (e.preventDefault(), first.focus());
  };
  return (
    <dialog ref={ref} className={`dialog dialog-${size}`} aria-labelledby={titleId} onClose={(e) => ownEvent(e) && onClose()} onCancel={(e) => ownEvent(e) && onClose()} onKeyDown={trap}>
      {open ? (
        <>
          <header className="dialog-header">
            <h2 id={titleId} className="dialog-title">
              {title}
            </h2>
            <button type="button" className="icon-btn" onClick={onClose} aria-label="Close">
              <Icon name="close" />
            </button>
          </header>
          <div className="dialog-body">{children}</div>
          {footer ? <footer className="dialog-footer">{footer}</footer> : null}
        </>
      ) : null}
    </dialog>
  );
}

export function PageHeader({ title, subtitle, actions }: { title: string; subtitle?: string; actions?: ReactNode }) {
  return (
    <header className="page-header">
      <div>
        <h1 className="page-title">{title}</h1>
        {subtitle ? <p className="page-subtitle">{subtitle}</p> : null}
      </div>
      {actions ? <div className="page-actions">{actions}</div> : null}
    </header>
  );
}

export function Tabs<T extends string>({ tabs, value, onChange, label }: { tabs: { id: T; label: string; icon?: IconName; count?: number }[]; value: T; onChange: (t: T) => void; label: string }) {
  return (
    <div className="tabs" role="tablist" aria-label={label}>
      {tabs.map((t) => (
        <button
          key={t.id}
          role="tab"
          type="button"
          aria-selected={t.id === value}
          tabIndex={t.id === value ? 0 : -1}
          className="tab"
          onClick={() => onChange(t.id)}
          onKeyDown={(e) => {
            const i = tabs.findIndex((x) => x.id === value);
            const to = e.key === "ArrowRight" ? (i + 1) % tabs.length : e.key === "ArrowLeft" ? (i - 1 + tabs.length) % tabs.length
              : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
            if (to < 0) return;
            e.preventDefault();
            onChange(tabs[to]!.id);
            // Roving focus: the newly selected tab takes focus (it is the only one with tabIndex 0).
            const list = e.currentTarget.parentElement;
            requestAnimationFrame(() => (list?.querySelectorAll<HTMLElement>('[role="tab"]')[to])?.focus());
          }}
        >
          {t.icon ? <Icon name={t.icon} size={16} /> : null}
          {t.label}
          {t.count ? <span className="tab-count">{t.count}</span> : null}
        </button>
      ))}
    </div>
  );
}

export function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  return (
    <Button
      size="sm"
      variant="ghost"
      icon={done ? "approve" : "copy"}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        } catch {
          /* clipboard can be blocked; the text is on screen to copy by hand */
        }
      }}
    >
      {done ? "Copied" : label}
    </Button>
  );
}

export function formatDateTime(ms: number | null | undefined) {
  if (!ms) return "—";
  return new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
}

export function formatFingerprint(hex: string) {
  return hex.toUpperCase().match(/.{1,4}/g)?.join(" ") ?? hex;
}
