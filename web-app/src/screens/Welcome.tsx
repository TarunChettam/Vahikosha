import { ReactNode } from "react";
import { Icon } from "../ui/kit";

/** Two-column frame for every screen before sign-in: brand on the left, the task on the right. */
export function Welcome({ children }: { children: ReactNode }) {
  return (
    <div className="welcome">
      <aside className="welcome-brand">
        <img src="/vahikosha-horizontal-dark.svg" alt="Vahikosha" />
        <div className="welcome-pitch">
          <h2>Your business ledger, kept safe in your office.</h2>
          <p>Vahikosha works alongside TallyPrime. Your data is kept encrypted on your own Vahikosha server, and every change is recorded.</p>
          <ul className="welcome-points">
            <li>
              <Icon name="lock" />
              <span>Only devices the Owner approves can sign in.</span>
            </li>
            <li>
              <Icon name="audit-log" />
              <span>Every change is written to a tamper-evident log.</span>
            </li>
            <li>
              <Icon name="backup" />
              <span>Daily backups you can restore with your recovery code.</span>
            </li>
          </ul>
        </div>
        <p className="welcome-foot">Vahikosha 0.1 · Phase 1 preview</p>
      </aside>
      <main className="welcome-main">{children}</main>
    </div>
  );
}
