// Routes & Visits: beats, each person's plan for the day, and visits recorded at the shop.
// Location is taken only at check-in: one reading, at that moment, for that visit. Never
// continuously, never in the background. Nothing here writes to Tally.

import { useState } from "react";
import { Banner, PageHeader, Tabs } from "../../../ui/kit";
import { useSession } from "../../session";
import { DocForm } from "../sales/DocForm";
import { startOf, type VsTab, type VsView } from "./logic";
import { Plans } from "./Plans";
import { RouteEditor, Routes } from "./Routes";
import { OfflineNote, useOnline } from "./shared";
import { Team } from "./Team";
import { Today } from "./Today";
import type { Visit } from "./types";
import "./visits.css";

export function Visits() {
  const s = useSession();
  const [init] = useState(() => startOf(s.tab));
  const [tab, setTab] = useState<VsTab>(init.tab);
  const [view, setView] = useState<VsView>(init.view);
  const [routesN, setRoutesN] = useState(0);
  // Take order from a visit: the order form shows in place of the section; Today stays mounted
  // (hidden) so it can link the saved order to its visit and open the outcome sheet again.
  const [ordering, setOrdering] = useState<Visit | null>(null);
  const [orderSaved, setOrderSaved] = useState<{ visitId: string; docId: string } | null>(null);
  const online = useOnline();
  const go = (v: VsView) => (setView(v), window.scrollTo?.(0, 0));

  if (view.page === "route") {
    return <RouteEditor id={view.id} online={online} onBack={() => (setRoutesN((n) => n + 1), go({ page: "tabs" }))} onOpen={(id) => go({ page: "route", id })} />;
  }

  const tabs: { id: VsTab; label: string }[] = [
    { id: "today", label: "Today's visits" },
    { id: "plans", label: "Visit plans" },
    { id: "routes", label: "Routes (beats)" },
    { id: "team", label: "Team visits" },
  ];
  return (
    <>
      <div className={`page vs-page ${ordering ? "vs-off" : ""}`}>
        <PageHeader title="Routes & Visits" subtitle="Plan the day's visits and record each one at the shop. Location is taken only at check-in, once, for that visit." />
        {!online ? <OfflineNote field={tab === "today"} /> : null}
        <Tabs tabs={tabs} value={tab} onChange={setTab} label="Routes & Visits" />
        {tab === "today" ? (
          <Today online={online} onTakeOrder={(v) => (setOrdering(v), window.scrollTo?.(0, 0))} orderSaved={orderSaved} onOrderLinked={() => setOrderSaved(null)} onPlan={() => setTab("plans")} />
        ) : tab === "plans" ? (
          <Plans online={online} />
        ) : tab === "routes" ? (
          <Routes key={routesN} online={online} onOpen={(id) => go({ page: "route", id })} />
        ) : (
          <Team />
        )}
      </div>
      {ordering ? (
        <div className="page vs-order-note">
          <Banner tone="info">This order is for {ordering.party.name}. Once it is saved it is linked to your visit there.</Banner>
        </div>
      ) : null}
      {ordering ? (
        <DocForm kind="order" partyId={ordering.party.id}
          onCancel={() => setOrdering(null)}
          onSaved={(id) => {
            const v = ordering;
            setOrdering(null);
            setOrderSaved({ visitId: v.id, docId: id });
          }} />
      ) : null}
    </>
  );
}
