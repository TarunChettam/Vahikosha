import { useState } from "react";
import { PageHeader, Tabs } from "../../ui/kit";
import { IconName } from "../../ui/icons";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import { Users } from "./admin/Users";
import { Roles } from "./admin/Roles";
import { Devices } from "./admin/Devices";
import { Branches } from "./admin/Branches";
import { AuditLog } from "./admin/AuditLog";

type Tab = "users" | "devices" | "roles" | "branches" | "audit";

export function Administration() {
  const s = useSession();
  const devices = useLoad<{ attachments: { status: string }[] }>(s.can("devices") ? s.ws("/devices") : null);
  const pending = devices.data?.attachments.filter((a) => a.status === "pending").length ?? 0;
  const all: { id: Tab; label: string; icon: IconName; module: string; count?: number }[] = [
    { id: "users", label: "Users", icon: "users", module: "users" },
    { id: "devices", label: "Devices", icon: "devices", module: "devices", count: pending },
    { id: "roles", label: "Roles & permissions", icon: "roles", module: "roles" },
    { id: "branches", label: "Branches", icon: "branch", module: "branches" },
    { id: "audit", label: "Audit log", icon: "audit-log", module: "audit" },
  ];
  const tabs = all.filter((t) => s.can(t.module));
  const [tab, setTab] = useState<Tab>(tabs[0]?.id ?? "users");

  return (
    <div className="page">
      <PageHeader title="Administration" subtitle="People, their devices, what each role can do, and a record of every change." />
      <div>
        <Tabs label="Administration" tabs={tabs} value={tab} onChange={setTab} />
        <div role="tabpanel">
          {tab === "users" ? <Users /> : null}
          {tab === "devices" ? <Devices onChanged={devices.reload} /> : null}
          {tab === "roles" ? <Roles /> : null}
          {tab === "branches" ? <Branches /> : null}
          {tab === "audit" ? <AuditLog /> : null}
        </div>
      </div>
    </div>
  );
}
