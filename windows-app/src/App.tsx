import { useCallback, useEffect, useState } from "react";
import { bridge, LoginOutcome, Status } from "./bridge";
import { Banner, Loading } from "./ui/kit";
import { Connect } from "./screens/Connect";
import { Setup } from "./screens/Setup";
import { ChangePassword, PairWait, SignIn } from "./screens/SignIn";
import { AppCodeSetup } from "./screens/AppCodeSetup";
import { Shell } from "./shell/Shell";

type Stage =
  | { name: "loading" }
  | { name: "connect" }
  | { name: "setup" }
  | { name: "pair-wait" }
  | { name: "sign-in" }
  | { name: "change-password"; password: string; next: LoginOutcome }
  | { name: "app-code" }
  | { name: "shell" };

export function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [stage, setStage] = useState<Stage>({ name: "loading" });
  const [fatal, setFatal] = useState<string | null>(null);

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
    refresh().then((s) => {
      if (!s) return;
      if (!s.link) setStage({ name: "connect" });
      else if (s.signed_in) setStage({ name: "shell" });
      else if (s.link.status === "pending") setStage({ name: "pair-wait" });
      else setStage({ name: "sign-in" });
    });
  }, [refresh]);

  const afterLogin = (o: LoginOutcome) => setStage(o.app_code_setup_required ? { name: "app-code" } : { name: "shell" });
  const forget = async () => {
    await bridge.signOut().catch(() => undefined);
    await bridge.forgetServer();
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
      return <Connect status={status} onSetup={() => setStage({ name: "setup" })} onPaired={async () => { await refresh(); setStage({ name: "pair-wait" }); }} />;
    case "setup":
      return <Setup status={status} onBack={() => setStage({ name: "connect" })} onDone={toSignIn} />;
    case "pair-wait":
      return <PairWait status={status} onCheck={toSignIn} onForget={forget} />;
    case "sign-in":
      return (
        <SignIn
          status={status}
          onPending={async () => { await refresh(); setStage({ name: "pair-wait" }); }}
          onForget={forget}
          onSignedIn={(o, _id, password) => (o.must_change_password ? setStage({ name: "change-password", password, next: o }) : afterLogin(o))}
        />
      );
    case "change-password":
      return <ChangePassword currentPassword={stage.password} onDone={() => afterLogin(stage.next)} />;
    case "app-code":
      return <AppCodeSetup onDone={() => setStage({ name: "shell" })} onSignOut={async () => { await bridge.signOut(); await toSignIn(); }} />;
    case "shell":
      return <Shell onSignedOut={toSignIn} onForget={forget} />;
  }
}
