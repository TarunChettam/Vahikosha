export type Member = {
  member_id: string; user_id: string; login_id: string; display_name: string; email: string | null; mobile: string | null;
  role_code: string; role_name: string; status: string; version: number; app_code_enabled: boolean;
  /** True after an Owner revoked their sign-in. */
  sign_in_blocked?: boolean;
};
export type Role = { id: string; code: string; name: string; description: string | null; is_system: boolean; version: number; permissions: { module: string; action: string; scope: string }[] };
export type Attachment = {
  attachment_id: string; status: string; requested_at: number; activated_at: number | null; ended_at: number | null; note: string | null; version: number;
  device: { id: string; name: string; platform: string; os_version: string | null; app_version: string | null; security_status: string; registered_at: number; last_seen_at: number | null; last_sync_at: number | null };
  user: { id: string; display_name: string };
  /** The person's other companies of the same group, and whether this device is approved there. */
  companies?: OtherCompany[];
};

export type OtherCompany = { id: string; name: string; status: "active" | "pending" | "none"; can_allow: boolean };
