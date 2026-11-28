// Shapes shared with the Rust client core (windows-app/client-core). Keep in step with it.

export type Endpoint = { base_url: string; cert_sha256: string | null };

export type SavedLink = {
  endpoint: Endpoint;
  device_id: string;
  workspace_name: string | null;
  status: "pending" | "active" | string;
  last_login_id: string | null;
};

export type Status = {
  device_short_id: string;
  suggested_device_name: string;
  link: SavedLink | null;
  signed_in: boolean;
};

export type Health = {
  status: string;
  version: string;
  schema_version: number;
  setup_complete: boolean;
  server_id: string | null;
  cert_fingerprint: string | null;
};

export type WorkspaceInput = {
  name: string;
  business_type?: string | null;
  gstin?: string | null;
  pan?: string | null;
  state_code?: string | null;
  financial_year_start_month?: number | null;
};

export type SetupRequest = {
  organisation_name: string;
  server_name: string | null;
  workspace: WorkspaceInput;
  owner_login_id: string;
  owner_display_name: string;
  owner_password: string;
  owner_email: string | null;
  owner_mobile: string | null;
  device_name: string;
};

export type SetupOutcome = {
  recovery_code: string;
  organisation_id: string;
  workspace_id: string;
  user_id: string;
  device_id: string;
};

export type PairOutcome = { device_id: string; attachment_id: string; status: string; workspace_name: string };

export type LoginOutcome = {
  token: string;
  expires_at: number;
  user_id: string;
  app_code_setup_required: boolean;
  must_change_password: boolean;
};

export type Method = "GET" | "POST" | "PATCH" | "PUT" | "DELETE";

export class BridgeError extends Error {
  constructor(public code: string, message: string, public status?: number) {
    super(message);
  }
}

export interface Bridge {
  readonly kind: "desktop" | "browser-dev";
  status(): Promise<Status>;
  probe(endpoint: Endpoint | null): Promise<Health>;
  runSetup(req: SetupRequest): Promise<SetupOutcome>;
  pairDevice(endpoint: Endpoint, code: string, deviceName: string): Promise<PairOutcome>;
  signIn(loginId: string, password: string, appCode: string | null): Promise<LoginOutcome>;
  signOut(): Promise<void>;
  api<T = unknown>(method: Method, path: string, body?: unknown): Promise<T>;
  forgetServer(): Promise<void>;
}
