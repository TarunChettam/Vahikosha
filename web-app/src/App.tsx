import { useCallback, useEffect, useState } from "react";
import { bridge, LoginOutcome, onSignedOut, Status } from "./bridge";
import { Banner, Loading } from "./ui/kit";
import { Connect } from "./screens/Connect";
import { Setup } from "./screens/Setup";
import { ChangePassword, PairWait, SignIn } from "./screens/SignIn";
import { AppCodeSetup } from "./screens/AppCodeSetup";
import { Shell } from "./shell/Shell";
import * as offline from "./offline/store";
import { OfflineDesk, OfflineUnlock } from "./offline/OfflineDesk";

type Stage =
  | { name: "loading" }
  | { name: "connect" }
  | { name: "setup"; needsCode: boolean }
  | { name: "pair-wait" }
  | { name: "sign-in" }
  | { name: "change-password"; password: string; next: LoginOutcome }
  | { name: "app-code" }
  | { name: "shell" }
  | { name: "offline-unlock" }
  | { name: "offline" };

export function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [stage, setStage] = useState<Stage>({ name: "loading" });
  const [fatal, setFatal] = useState<string | null>(null);
  const [canOffline, setCanOffline] = useState(false);
  useEffect(() => {
    void offline.hasData(status?.link?.last_login_id).then(setCanOffline, () => setCanOffline(false));
  }, [status, stage.name]);

  const refresh = useCallback(async () => {
    try {
      const s = await bridge.status();
      setStatus(s);
      return s;
    } catch (e) {
      setFatal((e as Error).message);
      return null;
    }
  }, []);

  useEffect(() => {
    refresh().then(async (s) => {
      if (!s) return;
      if (!s.link) setStage({ name: "connect" });
      else if (s.signed_in) {
        // A sign-in kept from earlier in this tab: check it is still good.
        const ok = await bridge.api("GET", "/me").then(() => true, () => false);
        setStage(ok ? { name: "shell" } : { name: "sign-in" });
      } else if (s.link.status === "pending") setStage({ name: "pair-wait" });
      else setStage({ name: "sign-in" });
    });
  }, [refresh]);

  // The server ended the sign-in (expired, or the device was removed): back to sign in.
  useEffect(() => {
    onSignedOut.handler = () => {
      refresh().then(() => setStage((cur) => (cur.name === "shell" ? { name: "sign-in" } : cur)));
    };
    return () => {
      onSignedOut.handler = null;
    };
  }, [refresh]);

  const afterLogin = (o: LoginOutcome) => setStage(o.app_code_setup_required ? { name: "app-code" } : { name: "shell" });
  const forget = async () => {
    await offline.lock();
    await bridge.signOut().catch(() => undefined);
    await bridge.forgetDevice();
    await refresh();
    setStage({ name: "connect" });
  };
  const toSignIn = async () => {
    await refresh();
    setStage({ name: "sign-in" });
  };

  if (fatal) return <div className="page" style={{ maxWidth: 560, paddingTop: 80 }}><Banner tone="danger" title="Vahikosha could not start">{fatal}</Banner></div>;
  if (!status || stage.name === "loading") return <Loading label="Starting Vahikosha" />;

  switch (stage.name) {
    case "connect":
      return <Connect status={status} onSetup={(needsCode) => setStage({ name: "setup", needsCode })} onPaired={async () => { await refresh(); setStage({ name: "pair-wait" }); }} />;
    case "setup":
      return <Setup status={status} needsCode={stage.needsCode} onBack={() => setStage({ name: "connect" })} onDone={toSignIn} />;
    case "pair-wait":
      return <PairWait status={status} onCheck={toSignIn} onForget={forget} />;
    case "sign-in":
      return (
        <SignIn
          status={status}
          onPending={async () => { await refresh(); setStage({ name: "pair-wait" }); }}
          onForget={forget}
          onSignedIn={(o, loginId, password) => {
            // Ready the offline key while the password is at hand (it is never stored).
            void offline.prepare(loginId, password);
            if (o.must_change_password) setStage({ name: "change-password", password, next: o });
            else afterLogin(o);
          }}
          // Locking on Back keeps every saved item; only the key goes until the next unlock.
          onOffline={canOffline ? () => setStage({ name: "offline-unlock" }) : undefined}
        />
      );
    case "change-password":
      return <ChangePassword currentPassword={stage.password} onDone={() => afterLogin(stage.next)} />;
    case "app-code":
      return <AppCodeSetup onDone={() => setStage({ name: "shell" })} onSignOut={async () => { await bridge.signOut(); await toSignIn(); }} />;
    case "shell":
      return <Shell onSignedOut={toSignIn} onForget={forget} />;
    case "offline-unlock":
      return <OfflineUnlock login={status.link?.last_login_id ?? ""} unlock={offline.unlock} onUnlocked={() => setStage({ name: "offline" })} onBack={() => setStage({ name: "sign-in" })} />;
    case "offline":
      return <OfflineDesk login={status.link?.last_login_id ?? null} onBack={async () => { await offline.lock(); setStage({ name: "sign-in" }); }} backLabel="Sign in" />;
  }
}
