// Scanning a supplier bill with no signal, from the offline desk (the app opened without a
// connection). The pages are photos only, shrunk on the phone with no location, kept encrypted
// with the bill, and sent and read when the phone is back online (see purchaseScan.ts).

import { useState } from "react";
import { Banner, Button, Card } from "../ui/kit";
import { newClientId } from "../shell/pages/attachments/image";
import { PagePicker, type Page } from "../shell/pages/purchases/PagePicker";
import { offlineProblem, sourceOf } from "../shell/pages/purchases/scanRules";
import { purchaseScanItems } from "./purchaseScan";
import { savePurchaseScan, type PurchaseScanPlace } from "./store";

export function OfflinePurchases({ place, onSaved }: { place: PurchaseScanPlace; onSaved: () => void }) {
  const [billId, setBillId] = useState(newClientId);
  const [pages, setPages] = useState<Page[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  async function save() {
    setError(null);
    const problem = offlineProblem(pages);
    if (problem) return setError(problem);
    setBusy(true);
    try {
      const items = purchaseScanItems(billId, { id: place.workspace_id, name: place.workspace_name }, pages.map((x) => ({
        id: x.id, file_name: x.prepared.name, size: x.prepared.blob.size, width: x.prepared.width, height: x.prepared.height,
      })), Date.now(), { source: sourceOf(pages) });
      await savePurchaseScan(items, Object.fromEntries(pages.map((x) => [x.id, x.prepared.blob])));
      setNote(`Bill saved on this phone with ${pages.length} page${pages.length === 1 ? "" : "s"}. It is sent and read when you are back online.`);
      setBillId(newClientId());
      setPages([]);
      onSaved();
    } catch (e) {
      setError(e instanceof Error && e.message ? e.message : "The bill was not saved on this phone. Try again.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card title={`Scan a supplier bill for ${place.workspace_name}`}>
      <div className="form">
        <p className="muted">Photograph each page in order. Check the bill in Vahikosha once it has been read.</p>
        <PagePicker pages={pages} onChange={setPages} photosOnly disabled={busy} />
        {error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
        {note ? <Banner tone="success">{note}</Banner> : null}
        <div><Button variant="primary" icon="offline" busy={busy} disabled={!pages.length} onClick={() => void save()}>Save on this phone</Button></div>
      </div>
    </Card>
  );
}
