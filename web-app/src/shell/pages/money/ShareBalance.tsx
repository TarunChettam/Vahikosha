import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Dialog, Icon, Loading } from "../../../ui/kit";
import { Segmented } from "../../../ui/list";
import { useSession } from "../../session";
import { inr } from "./shared";

// Share a party's balance or statement (Tarun, 3 Dec 2026): ask every time whether to send one
// message for all companies or one per company, with the last choice for this party ticked; a
// short balance or a full statement; WhatsApp text or a PDF. Owed to and owed by stay apart.

type Mode = "one" | "each";
type Content = "balance" | "statement";
type Format = "text" | "pdf";
type Info = {
  party: string; phone: string | null; whatsapp: string | null;
  companies: { id: string; name: string; receivable_paise: number; payable_paise: number }[];
  last: { mode: Mode; content: Content; format: Format } | null;
  /** The Owner's setting: "together" puts "All companies in one" first. */
  view?: "together" | "separate";
};
type Message = { company: { id: string; name: string } | null; text: string; pdf: string };

export function ShareBalanceDialog({ partyId, open, onClose }: { partyId: string; open: boolean; onClose: () => void }) {
  const s = useSession();
  const [info, setInfo] = useState<Info | null>(null);
  const [mode, setMode] = useState<Mode>("one");
  const [content, setContent] = useState<Content>("balance");
  const [format, setFormat] = useState<Format>("text");
  const [out, setOut] = useState<{ messages: Message[]; whatsapp: string | null } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [copied, setCopied] = useState<number | null>(null);

  useEffect(() => {
    if (!open) return;
    setInfo(null);
    setOut(null);
    setErr(null);
    bridge
      .api<Info>("GET", s.ws(`/companies/parties/${partyId}/share`))
      .then((i) => {
        setInfo(i);
        // The first choice follows the Owner's setting; the last choice for this party wins.
        setMode(i.view === "separate" ? "each" : "one");
        if (i.last) (setMode(i.last.mode), setContent(i.last.content), setFormat(i.last.format));
      })
      .catch((e) => setErr((e as Error).message));
  }, [open, partyId, s]);

  async function make() {
    setBusy("make");
    setErr(null);
    try {
      setOut(await bridge.api("POST", s.ws(`/companies/parties/${partyId}/share`), { mode, content, format }));
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function pdf(m: Message, i: number, share: boolean) {
    setBusy(`pdf-${i}`);
    setErr(null);
    try {
      const blob = await bridge.download(m.pdf);
      const name = `${info?.party ?? "party"} ${m.company?.name ?? "all companies"} ${content}.pdf`.replace(/[^a-z0-9.]+/gi, "-");
      const file = new File([blob], name, { type: "application/pdf" });
      if (share && navigator.canShare?.({ files: [file] })) {
        await navigator.share({ files: [file], title: name, text: m.text.split("\n").slice(0, 2).join(" ") });
      } else {
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = name;
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
      }
    } catch (e) {
      if ((e as Error).name !== "AbortError") setErr((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  const many = (info?.companies.length ?? 0) > 1;
  const wa = (text: string) => `https://wa.me/${out?.whatsapp ?? ""}?text=${encodeURIComponent(text)}`;

  return (
    <Dialog open={open} title={info ? `Share with ${info.party}` : "Share balance"} onClose={onClose}
      footer={out ? <><Button variant="ghost" onClick={() => setOut(null)}>Change choice</Button><Button variant="primary" onClick={onClose}>Done</Button></>
        : <><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy === "make"} disabled={!info} onClick={() => void make()}>Next</Button></>}>
      {err ? <Banner tone="danger">{err}</Banner> : null}
      {!info && !err ? <Loading /> : null}
      {info && !out ? (
        <div className="form">
          {many ? (
            <div className="share-choice">
              <span className="field-label">How to send</span>
              <Segmented label="How to send" value={mode} onChange={setMode}
                options={(() => {
                  const one = { id: "one" as Mode, label: format === "pdf" ? "All companies in one PDF, with a summary" : "One message, all companies, with totals" };
                  const each = { id: "each" as Mode, label: format === "pdf" ? "One PDF per company" : "One message per company" };
                  return info.view === "separate" ? [each, one] : [one, each];
                })()} />
              <ul className="share-cos">
                {info.companies.map((c) => (
                  <li key={c.id}>
                    <span>{c.name}</span>
                    <span className="cell-sub num">
                      {c.receivable_paise ? `They owe ${inr(c.receivable_paise)}` : ""}
                      {c.receivable_paise && c.payable_paise ? " · " : ""}
                      {c.payable_paise ? `You owe ${inr(c.payable_paise)}` : ""}
                      {!c.receivable_paise && !c.payable_paise ? "Nothing pending" : ""}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          <div className="share-choice">
            <span className="field-label">What to send</span>
            <Segmented label="What to send" value={content} onChange={setContent}
              options={[{ id: "balance", label: "Short balance" }, { id: "statement", label: "Full statement" }]} />
          </div>
          <div className="share-choice">
            <span className="field-label">As</span>
            <Segmented label="As" value={format} onChange={setFormat} options={[{ id: "text", label: "WhatsApp text" }, { id: "pdf", label: "PDF" }]} />
          </div>
          <p className="cell-sub">
            {info.last ? "Your last choice for this party is ticked. " : ""}
            What they owe you and what you owe them are shown apart, never set off.
            {!info.whatsapp ? " This party has no mobile number, so WhatsApp asks whom to send to." : ""}
          </p>
        </div>
      ) : null}
      {out ? (
        <div className="form">
          {out.messages.length === 0 ? <Banner tone="info">Nothing is pending with this party in any company.</Banner> : null}
          {out.messages.map((m, i) => (
            <div key={i} className="share-msg">
              <div className="share-msg-head">
                <span className="cell-main">{m.company ? m.company.name : "All companies"}</span>
                {out.messages.length > 1 ? <span className="cell-sub">Message {i + 1} of {out.messages.length}</span> : null}
              </div>
              {format === "text" ? <pre className="share-text">{m.text}</pre> : null}
              <div className="row-actions">
                {format === "text" ? (
                  <>
                    <a className="btn btn-primary btn-sm" href={wa(m.text)} target="_blank" rel="noreferrer"><Icon name="whatsapp" size={16} /> <span>Send on WhatsApp</span></a>
                    <Button size="sm" onClick={() => void navigator.clipboard?.writeText(m.text).then(() => setCopied(i))}>{copied === i ? "Copied" : "Copy"}</Button>
                  </>
                ) : (
                  <>
                    <Button size="sm" variant="primary" icon="share" busy={busy === `pdf-${i}`} onClick={() => void pdf(m, i, true)}>Share PDF</Button>
                    <Button size="sm" icon="export" onClick={() => void pdf(m, i, false)}>Download</Button>
                  </>
                )}
              </div>
            </div>
          ))}
        </div>
      ) : null}
    </Dialog>
  );
}
