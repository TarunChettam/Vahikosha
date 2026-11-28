// Placeholder until the backup endpoints land later in Phase 1.
import { Card, EmptyState, PageHeader } from "../../ui/kit";

export function DataManagement() {
  return (
    <div className="page">
      <PageHeader title="Data Management" subtitle="Backups on this PC, and restore on a new PC." />
      <Card><EmptyState icon="backup" title="Backups">Coming shortly.</EmptyState></Card>
    </div>
  );
}
