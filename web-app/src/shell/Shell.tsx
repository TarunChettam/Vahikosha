import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { bridge, Health } from "../bridge";
import { Banner, Button, Icon, Loading, Select } from "../ui/kit";
import { ALL_SECTIONS, GROUPS, SectionId } from "./nav";
import { Me, Perm, Session, SessionContext } from "./session";
import { Dashboard } from "./pages/Dashboard";
import { Administration } from "./pages/Administration";
import { Business } from "./pages/Business";
import { Account } from "./pages/Account";
import { DataManagement } from "./pages/DataManagement";
import { ComingSoon } from "./pages/ComingSoon";
import { Tally, TallyChip } from "./pages/Tally";
import { Parties } from "./pages/Parties";
import { Receivables } from "./pages/Receivables";
import { Inventory } from "./pages/Inventory";
import { AllCompanies } from "./pages/AllCompanies";
import { GlobalSearch } from "./GlobalSearch";
import { PageBoundary } from "./PageBoundary";
import * as offline from "../offline/store";
import { OfflineDesk } from "../offline/OfflineDesk";

const WS_KEY = "vk-last-workspace";
const ALL = "__all_companies";

function safeGet(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function safeSet(key: string, v: string) {
  try {
    localStorage.setItem(key, v);
  } catch {
    /* per-device convenience only */
  }
}

export function Shell({ onSignedOut, onForget }: { onSignedOut: () => void; onForget: () => void }) {
  const [me, setMe] = useState<Me | null>(null);
  const [wsId, setWsId] = useState<string | null>(null);
  const [perms, setPerms] = useState<Perm[] | null>(null);
  const [section, setSection] = useState<SectionId>("dashboard");
  const [partyId, setPartyId] = useState<string | null>(null);
  const [productId, setProductId] = useState<string | null>(null);
  const [tab, setTab] = useState<{ t: string | null; n: number }>({ t: null, n: 0 });
  const [health, setHealth] = useState<Health | null>(null);
  const [online, setOnline] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [navOpen, setNavOpen] = useState(false);
  const [offlineDesk, setOfflineDesk] = useState(false);
  const [sentNote, setSentNote] = useState<string | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  // What to open once another business has been switched to (from All companies).
  const pendingOpen = useRef<{ party?: string; product?: string } | null>(null);

  const refreshMe = useCallback(async () => {
    const m = await bridge.api<Me>("GET", "/me");
    setMe(m);
    setWsId((cur) => {
      const want = cur ?? safeGet(WS_KEY);
      return m.workspaces.find((w) => w.id === want)?.id ?? m.workspaces[0]?.id ?? null;
    });
  }, []);

  useEffect(() => {
    refreshMe().catch((e) => setError((e as Error).message));
  }, [refreshMe]);

  // How the Owner wants the companies shown (together or separately), and which ones are chosen.
  const [group, setGroup] = useState<{ org: string; view: "together" | "separate"; cos: { id: string; name: string }[] } | null>(null);
  const [groupN, setGroupN] = useState(0);
  const orgOf = me?.workspaces.find((w) => w.id === wsId)?.organisation_id;
  const many = !!me && me.workspaces.filter((w) => w.organisation_id === orgOf).length > 1;
  useEffect(() => {
    if (!wsId || !many) return setGroup(null);
    let live = true;
    bridge
      .api<{ view: "together" | "separate"; companies: { id: string; name: string; included: boolean }[] }>("GET", `/w/${wsId}/companies`)
      .then((r) => live && setGroup({ org: orgOf ?? "", view: r.view ?? "together", cos: r.companies.filter((c) => c.included).map(({ id, name }) => ({ id, name })) }))
      .catch(() => live && setGroup(null));
    return () => {
      live = false;
    };
  }, [wsId, many, orgOf, groupN]);

  // This device's state in the person's other companies. A device approved in one company only
  // cannot show "All companies together" (Tarun, 9 Dec 2026), so offer to allow it in the rest.
  const [thisDevice, setThisDevice] = useState<{ attachment_id: string; version: number; companies: { id: string; name: string; status: string; can_allow: boolean }[] } | null>(null);
  const [allowBusy, setAllowBusy] = useState(false);
  const [allowError, setAllowError] = useState<string | null>(null);
  useEffect(() => {
    if (!wsId) return;
    let live = true;
    bridge
      .api<NonNullable<typeof thisDevice>>("GET", `/w/${wsId}/devices/this-device`)
      .then((r) => live && setThisDevice(r))
      .catch(() => live && setThisDevice(null));
    return () => {
      live = false;
    };
  }, [wsId, groupN]);
  const missing = thisDevice?.companies.filter((c) => c.status !== "active") ?? [];
  const allowAll = useCallback(async () => {
    if (!thisDevice || !wsId) return;
    setAllowBusy(true);
    setAllowError(null);
    try {
      await bridge.api("POST", `/w/${wsId}/devices/attachments/${thisDevice.attachment_id}/allow-in`, {
        version: thisDevice.version,
        workspace_ids: thisDevice.companies.filter((c) => c.status !== "active" && c.can_allow).map((c) => c.id),
      });
      await refreshMe();
      setGroupN((n) => n + 1);
    } catch (e) {
      setAllowError((e as Error).message);
    } finally {
      setAllowBusy(false);
    }
  }, [thisDevice, wsId, refreshMe]);

  useEffect(() => {
    if (!wsId) return;
    safeSet(WS_KEY, wsId);
    setPerms(null);
    setPartyId(pendingOpen.current?.party ?? null);
    setProductId(pendingOpen.current?.product ?? null);
    pendingOpen.current = null;
    bridge
      .api<{ permissions: Perm[] }>("GET", `/w/${wsId}/me/permissions`)
      .then((p) => setPerms(p.permissions))
      .catch((e) => setError((e as Error).message));
  }, [wsId]);

  // Server status for the top bar: checked every 30 seconds, and at once when the phone or PC
  // says its connection came or went.
  useEffect(() => {
    let live = true;
    const tick = () =>
      bridge
        .api<Health>("GET", "/health")
        .then((h) => live && (setHealth(h), setOnline(true)))
        .catch(() => live && setOnline(false));
    tick();
    const t = setInterval(tick, 30_000);
    const gone = () => setOnline(false);
    window.addEventListener("online", tick);
    window.addEventListener("offline", gone);
    return () => {
      live = false;
      clearInterval(t);
      window.removeEventListener("online", tick);
      window.removeEventListener("offline", gone);
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        searchRef.current?.focus();
      }
      if (e.key === "Escape") setMenu(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const signOut = useCallback(() => {
    void offline.lock();
    bridge.signOut().finally(onSignedOut);
  }, [onSignedOut]);

  const session: Session | null = useMemo(() => {
    if (!me || !wsId || !perms) return null;
    const workspace = me.workspaces.find((w) => w.id === wsId)!;
    return {
      me,
      workspaceId: wsId,
      workspace,
      perms,
      can: (module, action = "view") => perms.some((p) => p.module === module && p.action === action),
      scope: (module, action = "view") => {
        const rank = { own: 0, branch: 1, workspace: 2 } as const;
        let best: Perm["scope"] | null = null;
        for (const p of perms) if (p.module === module && p.action === action && (!best || rank[p.scope] > rank[best])) best = p.scope;
        return best;
      },
      partyId,
      openParty: (id) => {
        setPartyId(id);
        if (id) (setProductId(null), setSection("parties"));
        window.scrollTo?.(0, 0);
      },
      productId,
      openProduct: (id) => {
        setProductId(id);
        if (id) (setPartyId(null), setSection("inventory"));
        window.scrollTo?.(0, 0);
      },
      go: (id, t) => {
        setPartyId(null);
        setProductId(null);
        setSection(id);
        setTab((x) => ({ t: t ?? null, n: x.n + 1 }));
      },
      tab: tab.t,
      ws: (path) => `/w/${wsId}${path}`,
      openCompany: (id, sec, open) => {
        setSection(sec);
        setTab((x) => ({ t: null, n: x.n + 1 }));
        if (id === wsId) {
          setPartyId(open?.party ?? null);
          setProductId(open?.product ?? null);
        } else {
          pendingOpen.current = open ?? null;
          setWsId(id);
        }
        window.scrollTo?.(0, 0);
      },
      sameOrg: me.workspaces.filter((w) => w.organisation_id === workspace.organisation_id),
      together: !!group && group.view === "together" && group.cos.length > 1,
      groupCompanies: group?.cos ?? [],
      reloadGroup: () => setGroupN((n) => n + 1),
      refreshMe,
      signOut,
    };
  }, [me, wsId, perms, refreshMe, signOut, partyId, productId, tab, group]);

  // Field staff: keep their parties and bills on the phone for offline work, and send what was
  // written offline as soon as the server answers.
  const fieldWork = !!session?.can("receivables", "create");
  useEffect(() => {
    if (!session || !fieldWork || !online) return;
    let live = true;
    (async () => {
      if (!(await offline.isUnlocked())) return;
      const r = await offline.flush((m, p, b) => bridge.api(m, p, b), session.workspaceId);
      if (live && (r.sent || r.refused)) setSentNote(r.refused ? `${r.sent} sent from offline work; ${r.refused} not accepted, see Work offline.` : `${r.sent} entr${r.sent === 1 ? "y" : "ies"} written offline sent to Vahikosha.`);
      const cur = await offline.load();
      if (!cur.pack || cur.pack.workspace_id !== session.workspaceId || Date.now() - cur.pack.made_at > 15 * 60_000) {
        const pack = await bridge.api<Omit<offline.Pack, "workspace_id" | "workspace_name">>("GET", session.ws("/money/offline-pack"));
        await offline.setPack({ ...pack, workspace_id: session.workspaceId, workspace_name: session.workspace.name });
      }
    })().catch(() => undefined);
    return () => {
      live = false;
    };
  }, [session, fieldWork, online]);

  // Anyone who sees products: keep the catalogue, small photos and the prices they may see on the
  // phone, so it opens with no signal. Refreshed every half hour while online.
  const catalogueWork = !!session?.can("inventory");
  useEffect(() => {
    if (!session || !catalogueWork || !online) return;
    let live = true;
    const run = async () => {
      if (!(await offline.isUnlocked())) return;
      const cur = await offline.load();
      let cat = cur.catalogue;
      if (!cat || cat.workspace_id !== session.workspaceId || Date.now() - cat.made_at > 30 * 60_000) {
        const pack = await bridge.api<Omit<offline.CataloguePack, "workspace_id">>("GET", session.ws("/catalogue/offline-pack"));
        cat = { ...pack, workspace_id: session.workspaceId };
        await offline.setCatalogue(cat);
      }
      // Photos a few at a time, only the ones not on the phone yet.
      for (const p of cat.products) {
        if (!live) return;
        if (!p.image_id || (await offline.hasThumb(p.image_id))) continue;
        const blob = await bridge.download(session.ws(`/product-photos/${p.image_id}?size=thumb`)).catch(() => null);
        if (blob) await offline.putThumb(p.image_id, blob);
      }
    };
    void run().catch(() => undefined);
    const t = setInterval(() => void run().catch(() => undefined), 30 * 60_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [session, catalogueWork, online]);

  if (error && !session) {
    return (
      <div className="page" style={{ maxWidth: 560, paddingTop: 80 }}>
        <Banner tone="danger" title="Could not open Vahikosha">{error}</Banner>
        <div><Button onClick={signOut}>Back to sign in</Button></div>
      </div>
    );
  }
  if (me && me.workspaces.length === 0) {
    return (
      <div className="page" style={{ maxWidth: 560, paddingTop: 80 }}>
        <Banner tone="warning" title="No business available on this device">
          Your user ID is not approved for any business on this device. Ask your Owner to approve this device for you.
        </Banner>
        <div><Button onClick={signOut}>Sign out</Button></div>
      </div>
    );
  }
  if (!session) return <Loading label="Opening Vahikosha" />;

  const visible = (id: SectionId) => {
    const s = ALL_SECTIONS.find((x) => x.id === id)!;
    // Each company separately: the combined screens are hidden.
    if (id === "companies") return session.sameOrg.length > 1 && group?.view !== "separate";
    if (id === "administration") return ["users", "roles", "devices", "branches", "audit"].some((m) => session.can(m));
    return s.module === null || session.can(s.module);
  };
  const current = visible(section) ? section : "dashboard";
  const sec = ALL_SECTIONS.find((s) => s.id === current)!;
  const initials = session.me.user.display_name.split(/\s+/).map((w) => w[0]).slice(0, 2).join("").toUpperCase();

  return (
    <SessionContext.Provider value={session}>
      <div className="shell" data-nav-open={navOpen || undefined}>
        <a href="#main" className="sr-only">Skip to content</a>
        {navOpen ? <div className="nav-scrim" onClick={() => setNavOpen(false)} aria-hidden /> : null}
        <nav className="sidebar" aria-label="Main" id="main-nav">
          <div className="sidebar-logo">
            <img src="/vahikosha-horizontal-dark.svg" alt="Vahikosha" />
          </div>
          <div className="nav">
            {GROUPS.map((g) => {
              const items = g.sections.filter((s) => visible(s.id));
              if (!items.length) return null;
              return (
                <div className="nav-group" key={g.label}>
                  <p className="nav-group-title">{g.label}</p>
                  {items.map((s) => (
                    <button key={s.id} type="button" className="nav-item" aria-current={s.id === current ? "page" : undefined} onClick={() => (setSection(s.id), setPartyId(null), setProductId(null), setTab((x) => ({ t: null, n: x.n + 1 })), setNavOpen(false))}>
                      <Icon name={s.icon} />
                      <span title={s.label}>{s.short}</span>
                      {s.phase > 4 ? <span className="nav-soon" aria-label={`coming in phase ${s.phase}`}>Soon</span> : null}
                    </button>
                  ))}
                </div>
              );
            })}
          </div>
        </nav>

        <header className="topbar">
          <button type="button" className="icon-btn nav-toggle" aria-label="Menu" aria-controls="main-nav" aria-expanded={navOpen} onClick={() => setNavOpen((o) => !o)}>
            <Icon name="menu" />
          </button>
          <label className="sr-only" htmlFor="ws-switch">Business</label>
          <Select
            id="ws-switch"
            value={current === "companies" ? ALL : session.workspaceId}
            onChange={(e) => {
              const v = e.target.value;
              if (v === ALL) return session.go("companies");
              if (current === "companies") setSection("dashboard");
              if (v !== session.workspaceId) setWsId(v);
            }}
            disabled={session.me.workspaces.length < 2}
          >
            {visible("companies") ? <option value={ALL}>All companies</option> : null}
            {session.me.workspaces.map((w) => (
              <option key={w.id} value={w.id}>{w.name}</option>
            ))}
          </Select>
          {session.can("parties") || session.can("inventory") ? <GlobalSearch inputRef={searchRef} /> : null}
          <span className="topbar-spacer" />
          <span className={`chip ${online ? "chip-ok" : "chip-off"}`} title={health ? `Server ${health.version}` : undefined}>
            <Icon name={online ? "status-success" : "offline"} size={16} />
            <span className="chip-text">{online ? "Connected" : "Not reachable"}</span>
          </span>
          {session.can("tally", "view") ? <TallyChip onOpen={() => setSection("tally")} /> : null}
          <button type="button" className="icon-btn" aria-label="Notifications" disabled>
            <Icon name="notifications" />
          </button>
          <button type="button" className="profile-btn" aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu((m) => !m)}>
            <span className="avatar" aria-hidden>{initials}</span>
            <span>{session.me.user.display_name}</span>
            <Icon name="expand" size={16} />
          </button>
          {menu ? (
            <div className="menu" role="menu">
              <div className="menu-head">
                <div className="cell-main">{session.me.user.display_name}</div>
                <div className="cell-sub">{session.workspace.role_name} · {session.me.user.login_id}</div>
              </div>
              <button role="menuitem" type="button" className="menu-item" onClick={() => (setSection("account"), setMenu(false))}>
                <Icon name="account" size={16} /> My account
              </button>
              <button role="menuitem" type="button" className="menu-item" onClick={signOut}>
                <Icon name="logout" size={16} /> Sign out
              </button>
            </div>
          ) : null}
        </header>

        <main id="main" className="content" onClick={() => menu && setMenu(false)}>
          {!online ? (
            <div className="content-banner">
              <Banner tone="warning" title="Vahikosha not reachable" action={(fieldWork || catalogueWork) && !offlineDesk ? <Button size="sm" icon="offline" onClick={() => setOfflineDesk(true)}>Work offline</Button> : undefined}>
                Check your internet connection. {fieldWork ? "You can still write receipts and notes offline; they are sent when you are back." : "Changes cannot be saved until it is back."}
              </Banner>
            </div>
          ) : null}
          {online && missing.length ? (
            <div className="content-banner">
              <Banner
                tone="warning"
                title={`This device opens only ${session.workspace.name}`}
                action={missing.some((c) => c.can_allow) ? <Button size="sm" variant="primary" busy={allowBusy} onClick={allowAll}>Allow this device in all my companies</Button> : undefined}
              >
                {`You also have ${missing.map((c) => c.name).join(", ")}. `}
                {missing.some((c) => c.can_allow) ? "Allow this device there too, so balances, statements and stock show all companies together." : "Ask your Owner to allow this device there too (Administration, Devices)."}
                {allowError ? ` ${allowError}` : ""}
              </Banner>
            </div>
          ) : null}
          {sentNote ? <div className="content-banner"><Banner tone="success" action={<Button size="sm" variant="ghost" onClick={() => setSentNote(null)}>Close</Button>}>{sentNote}</Banner></div> : null}
          {offlineDesk ? <OfflineDesk onBack={() => setOfflineDesk(false)} backLabel={online ? "Back to Vahikosha" : "Back"} /> : null}
          <PageBoundary resetKey={`${current}|${partyId ?? ""}|${productId ?? ""}`}>
          <div key={`${current}|${tab.n}`} className="contents" hidden={offlineDesk || undefined}>
          {current === "dashboard" ? (
            <Dashboard health={health} online={online} onGo={session.go} />
          ) : current === "companies" ? (
            <AllCompanies />
          ) : current === "administration" ? (
            <Administration />
          ) : current === "business" ? (
            <Business />
          ) : current === "account" ? (
            <Account onForget={onForget} />
          ) : current === "data" ? (
            <DataManagement />
          ) : current === "tally" ? (
            <Tally />
          ) : current === "parties" ? (
            <Parties />
          ) : current === "receivables" ? (
            <Receivables />
          ) : current === "inventory" ? (
            <Inventory />
          ) : (
            <ComingSoon section={sec} />
          )}
          </div>
          </PageBoundary>
        </main>
      </div>
    </SessionContext.Provider>
  );
}
