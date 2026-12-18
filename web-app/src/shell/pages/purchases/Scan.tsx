// Scan a supplier bill: pages first (camera on a phone, drop or pick on a PC), then send. Online:
// the bill is made with an ID from this device, each page is uploaded with its own ID, and reading
// starts; the review opens and shows "Reading the bill…". A dropped connection keeps everything on
// screen; "Try again" carries on with the same IDs, so nothing is sent twice. With no connection
// the bill and its photos are kept on the phone, encrypted, and sent when it is back online.

import { useState } from "react";
import { bridge } from "../../../bridge";
import * as offline from "../../../offline/store";
import { purchaseScanItems } from "../../../offline/purchaseScan";
import { Banner, Button, PageHeader, Select, Field } from "../../../ui/kit";
import { useSession } from "../../session";
import { useOnline } from "../dispatch/shared";
import { uploadFile } from "../attachments/useAttachments";
import { explain as explainFile } from "../attachments/logic";
import { explain, KIND_LABEL } from "./logic";
import { PagePicker, type Page } from "./PagePicker";
import { NO_PROGRESS, nextStep, offlineProblem, sourceOf, type Progress } from "./scanRules";
import { newClientId } from "../attachments/image";
import type { Bill, BillKind } from "./types";

export function Scan({ readingAvailable, onCancel, onOpen }: { readingAvailable: boolean | null; onCancel: () => void; onOpen: (id: string) => void }) {
  const s = useSession();
  const online = useOnline();
  // One ID for this bill, kept on every try (and on the phone, if it goes offline).
  const [billId, setBillId] = useState(newClientId);
  const [pages, setPages] = useState<Page[]>([]);
  const [kind, setKind] = useState<BillKind>("goods");
  const [progress, setProgress] = useState<Progress>(NO_PROGRESS);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<{ text: string; network: boolean } | null>(null);
  const [saved, setSaved] = useState<number | null>(null);

  async function send() {
    setError(null);
    let p = progress;
    const ids = pages.map((x) => x.id);
    try {
      for (;;) {
        const next = nextStep(p, ids);
        if (next.step === "done") break;
        if (next.step === "create") {
          setBusy("Starting the bill");
          await bridge.api<Bill>("POST", s.ws("/purchases/bills"), { id: billId, source: sourceOf(pages), kind });
          p = { ...p, created: true };
        } else if (next.step === "page") {
          setBusy(`Sending page ${next.n} of ${ids.length}`);
          const page = pages.find((x) => x.id === next.id)!;
          await uploadFile(s.workspaceId, "purchase_bill", billId, page.prepared, page.id, null);
          p = { ...p, sent: [...p.sent, page.id] };
        } else {
          setBusy("Starting to read");
          await bridge.api<Bill>("POST", s.ws(`/purchases/bills/${encodeURIComponent(billId)}/read`), {});
          p = { ...p, read: true };
        }
        setProgress(p);
      }
      onOpen(billId);
    } catch (e) {
      const network = (e as { code?: string })?.code === "network";
      const stepNow = nextStep(p, ids).step;
      setError({ network, text: stepNow === "page" ? explainFile(e, "add") : explain(e).text });
    } finally {
      setBusy(null);
    }
  }

  async function keepOnPhone() {
    setError(null);
    const problem = offlineProblem(pages);
    if (problem) return setError({ text: problem, network: false });
    if (!(await offline.unlockedFor(s.me.user.login_id))) {
      return setError({ network: false, text: "Offline work on this phone is locked. Sign out and sign in again (or open Work offline and enter your password), then save the bill again." });
    }
    setBusy("Saving on this phone");
    try {
      const items = purchaseScanItems(billId, { id: s.workspaceId, name: s.workspace.name }, pages.map((x) => ({
        id: x.id, file_name: x.prepared.name, size: x.prepared.blob.size, width: x.prepared.width, height: x.prepared.height,
      })), Date.now(), { kind, source: sourceOf(pages) });
      await offline.savePurchaseScan(items, Object.fromEntries(pages.map((x) => [x.id, x.prepared.blob])));
      setSaved(pages.length);
    } catch (e) {
      setError({ network: false, text: e instanceof Error && e.message ? e.message : "The bill was not saved on this phone. Try again." });
    } finally {
      setBusy(null);
    }
  }

  function another() {
    setBillId(newClientId());
    setPages([]);
    setProgress(NO_PROGRESS);
    setSaved(null);
    setError(null);
  }

  if (saved != null) {
    return (
      <div className="page pb-screen">
        <PageHeader title="Bill saved on this phone" />
        <Banner tone="success" title={`${saved} page${saved === 1 ? "" : "s"} kept on this phone`}>
          They are locked with your password and sent to Vahikosha when the phone is back online; the bill is read after its last page arrives. You can see it under Work offline, Waiting to be sent.
        </Banner>
        <div className="filters">
          <Button variant="primary" icon="camera" onClick={another}>Scan another bill</Button>
          <Button icon="back" onClick={onCancel}>Back to bills</Button>
        </div>
      </div>
    );
  }

  const started = progress.created || progress.sent.length > 0;
  const canOffline = pages.length > 0 && !offlineProblem(pages);
  return (
    <div className="page pb-screen pb-scan">
      <PageHeader title="Scan a supplier bill" subtitle="Photograph each page in order, or add the bill's PDF. Nothing is written to Tally."
        actions={<Button icon="back" onClick={onCancel} disabled={!!busy}>Back to bills</Button>} />
      {readingAvailable === false ? (
        <Banner tone="info" title="Bill reading is off">
          The bill opens for you to type in. A QR code on a photo of an e-invoice is still read. The Owner can turn reading on under Purchases, Settings.
        </Banner>
      ) : null}
      {!online ? (
        <Banner tone="warning" title="No connection">
          Take the photos now. The bill is kept on this phone, locked with your password, and sent and read when you are back online.
        </Banner>
      ) : null}
      <PagePicker pages={pages} onChange={setPages} photosOnly={!online} disabled={!!busy || progress.read} sent={new Set(progress.sent)} />
      <div className="form-row pb-scan-kind">
        <Field label="What the bill is for" hint="Goods go into stock; an expense bill (rent, repairs, freight) goes to an expense ledger.">
          {(p) => (
            <Select {...p} value={kind} disabled={started || !!busy} onChange={(e) => setKind(e.target.value as BillKind)}>
              {(Object.keys(KIND_LABEL) as BillKind[]).map((k) => <option key={k} value={k}>{KIND_LABEL[k]}</option>)}
            </Select>
          )}
        </Field>
      </div>
      {error ? (
        <Banner tone={error.network ? "warning" : "danger"} title={error.network ? "Not sent yet" : "Could not send the bill"}
          action={error.network && canOffline ? <Button size="sm" icon="offline" onClick={() => void keepOnPhone()}>Keep on this phone</Button> : undefined}>
          {error.text}{error.network && started ? " What was sent is kept; Try again carries on from there." : ""}
        </Banner>
      ) : null}
      {busy ? <p className="cell-sub" role="status">{busy}…</p> : null}
      <div className="save-bar pb-scan-bar">
        <div className="filters">
          {online ? (
            <Button variant="primary" icon={error ? "refresh" : "purchase"} busy={!!busy} disabled={!pages.length} onClick={() => void send()}>
              {error ? "Try again" : `Send ${pages.length ? `${pages.length} page${pages.length === 1 ? "" : "s"}` : "the bill"} and read`}
            </Button>
          ) : (
            <Button variant="primary" icon="offline" busy={!!busy} disabled={!canOffline} onClick={() => void keepOnPhone()}>Save on this phone</Button>
          )}
          <Button variant="ghost" disabled={!!busy} onClick={onCancel}>Cancel</Button>
        </div>
      </div>
    </div>
  );
}
