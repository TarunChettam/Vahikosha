// Dispatch & Delivery: goods leaving the warehouse against confirmed orders, kept in Vahikosha
// only. Nothing here writes to Tally; dispatch is allowed before the Tally invoice exists and
// says so until the accountant links one. Delivery is a status with a date, an optional
// received-by name and a note. No offline copy: changes need the server.

import { useState } from "react";
import { PageHeader, Tabs } from "../../../ui/kit";
import { useSession } from "../../session";
import { DispatchPage } from "./DispatchPage";
import { Dispatches } from "./Dispatches";
import { startOf, type DsTab, type DsView } from "./logic";
import { PickListPage, PickLists } from "./PickList";
import { Ready } from "./Ready";
import { OfflineNote, useOnline } from "./shared";
import { Transporters } from "./Transporters";

export function Dispatch() {
  const s = useSession();
  const [init] = useState(() => startOf(s.tab));
  const [tab, setTab] = useState<DsTab>(init.tab);
  const [view, setView] = useState<DsView>(init.view);
  const online = useOnline();
  const go = (v: DsView) => (setView(v), window.scrollTo?.(0, 0));
  const open = (id: string) => go({ page: "dispatch", id });
  const pick = (p: { date?: string; ids?: string[]; from?: string }) => go({ page: "picklist", ...p });

  if (view.page === "dispatch") {
    return <DispatchPage id={view.id} onBack={() => go({ page: "tabs" })} onPrint={(id) => pick({ ids: [id], from: id })} online={online} />;
  }
  if (view.page === "picklist") {
    return <PickListPage date={view.date} ids={view.ids} onBack={() => go(view.from ? { page: "dispatch", id: view.from } : { page: "tabs" })} onOpen={open} />;
  }

  const tabs: { id: DsTab; label: string }[] = [
    { id: "ready", label: "Ready to dispatch" },
    { id: "dispatches", label: "Dispatches" },
    { id: "transporters", label: "Transporters" },
    { id: "picklists", label: "Pick lists" },
  ];
  return (
    <div className="page">
      <PageHeader title="Dispatch & Delivery" subtitle="Plan dispatches from confirmed orders, pack, send and record delivery. Nothing here is written to Tally." />
      {!online ? <OfflineNote /> : null}
      <Tabs tabs={tabs} value={tab} onChange={setTab} label="Dispatch" />
      {tab === "ready" ? <Ready focusPart={init.part} onOpen={open} online={online} />
        : tab === "dispatches" ? <Dispatches onOpen={open} onPrint={(ids) => pick({ ids })} />
        : tab === "transporters" ? <Transporters online={online} />
        : <PickLists onShow={pick} />}
    </div>
  );
}
