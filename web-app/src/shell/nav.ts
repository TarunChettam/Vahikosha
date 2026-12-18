import type { IconName } from "../ui/icons";

// The 16 sections from the master brief, in five groups. `module` is the permission module
// that decides who sees the section; `phase` is the roadmap phase that builds it.

export type SectionId =
  | "dashboard" | "companies" | "parties" | "sales" | "purchases" | "communication" | "reports"
  | "receivables" | "routes" | "tally"
  | "inventory" | "dispatch"
  | "service"
  | "administration" | "business" | "account" | "data" | "licence";

export type Section = { id: SectionId; label: string; short: string; icon: IconName; module: string | null; phase: number; summary: string; items: string[]; ready?: boolean };

export const GROUPS: { label: string; sections: Section[] }[] = [
  {
    label: "Work",
    sections: [
      { id: "dashboard", short: "Dashboard", label: "Dashboard", icon: "dashboard", module: "dashboard", phase: 1, summary: "", items: [] },
      { id: "companies", short: "All companies", label: "All companies", icon: "all-companies", module: null, phase: 1, summary: "", items: [] },
      { id: "parties", short: "Parties", label: "Parties & Relationships", icon: "parties", module: "parties", phase: 3, summary: "One profile for every customer, dealer, supplier, transporter and service partner.", items: ["All parties, customers, dealers, suppliers", "Contacts and party groups", "Territories", "Party activity timeline"] },
      { id: "sales", short: "Sales & Orders", label: "Sales & Orders", icon: "sales-order", module: "sales", phase: 5, summary: "Quotations and sales orders, with the previous billed price shown as you type.", items: ["Quotations", "Sales orders and approvals", "Order status and history"], ready: true },
      { id: "purchases", short: "Purchases", label: "Purchase bills", icon: "purchase", module: "purchases", phase: 5, summary: "Scan supplier bills, check what was read and get them ready for Tally.", items: ["Scan a bill", "Bills to check", "Ready to push"], ready: true },
      { id: "communication", short: "Communication", label: "Communication Centre", icon: "communication", module: "communication", phase: 7, summary: "Ready-to-send WhatsApp messages and reminders from templates. You press Send.", items: ["Message templates", "Payment reminders", "Order and dispatch updates"] },
      { id: "reports", short: "Reports", label: "Reports & Analytics", icon: "reports", module: "reports", phase: 9, summary: "Outstanding, collections, sales and stock reports with export and print.", items: ["Receivables ageing", "Collections", "Sales and stock reports"] },
    ],
  },
  {
    label: "Money",
    sections: [
      { id: "receivables", short: "Receivables", label: "Payments & Receivables", icon: "receivables", module: "receivables", phase: 3, summary: "Who owes what, follow-ups and receipts, read from TallyPrime.", items: ["Outstanding by party and bill", "Receipts and follow-ups", "Promises to pay"] },
      { id: "routes", short: "Routes & Visits", label: "Routes & Visits", icon: "route", module: "routes", phase: 5, summary: "Beats, each person's visit plan for the day, and visits recorded at the shop. Location is taken only at check-in.", items: ["Today's visits", "Visit plans", "Routes (beats)", "Team visits"], ready: true },
      { id: "tally", short: "Tally", label: "Tally Integration", icon: "tally", module: "tally", phase: 2, summary: "A read-only copy of your TallyPrime or Tally.ERP 9 company, kept up to date.", items: ["Company connection", "Sync status and history", "Posting queue with approval"] },
    ],
  },
  {
    label: "Stock and dispatch",
    sections: [
      { id: "inventory", short: "Inventory", label: "Inventory & Stock", icon: "inventory", module: "inventory", phase: 4, summary: "Product catalogue with photos, stock by godown and batch, and expiry.", items: ["Product catalogue", "Stock by godown", "Price lists", "Low stock and expiry alerts"] },
      { id: "dispatch", short: "Dispatch", label: "Dispatch & Delivery", icon: "dispatch", module: "dispatch", phase: 5, summary: "Plan dispatches from confirmed orders, print pick lists, assign transporters and record delivery.", items: ["Ready to dispatch", "Dispatches", "Transporters", "Pick lists"], ready: true },
    ],
  },
  {
    label: "Service",
    sections: [
      { id: "service", short: "Service", label: "Service Management", icon: "service", module: "service", phase: 6, summary: "Complaints, service visits and warranties.", items: ["Service requests", "Technician visits", "Warranty records"] },
    ],
  },
  {
    label: "Admin",
    sections: [
      { id: "administration", short: "Administration", label: "Administration", icon: "administration", module: "users", phase: 1, summary: "", items: [] },
      { id: "business", short: "Business profile", label: "Profile & Business", icon: "workspace", module: "business", phase: 1, summary: "", items: [] },
      { id: "account", short: "My account", label: "Account Management", icon: "account", module: null, phase: 1, summary: "", items: [] },
      { id: "data", short: "Data & backups", label: "Data Management", icon: "backup", module: "data", phase: 1, summary: "Daily encrypted backups, restore with your recovery code, and later Google Drive backup.", items: ["Backup now and backup history", "Restore with your recovery code", "Google Drive backup (Standard and Pro)"] },
      { id: "licence", short: "Licence", label: "Licensing & Subscription", icon: "licence", module: "licence", phase: 8, summary: "Your plan, devices allowed, renewals and invoices.", items: ["Current plan and limits", "Renew or upgrade with Cashfree", "Invoices"] },
    ],
  },
];

export const ALL_SECTIONS = GROUPS.flatMap((g) => g.sections);
