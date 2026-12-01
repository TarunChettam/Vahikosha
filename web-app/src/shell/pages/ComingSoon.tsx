import { Card, EmptyState, PageHeader } from "../../ui/kit";
import type { Section } from "../nav";

export function ComingSoon({ section }: { section: Section }) {
  return (
    <div className="page">
      <PageHeader title={section.label} subtitle={section.summary} />
      <Card>
        <EmptyState icon={section.icon} title={`Arrives in Phase ${section.phase}`}>
          <p>This section is planned and its permissions already exist, so roles you set up now will carry over.</p>
          <ul style={{ textAlign: "left", margin: 0 }}>
            {section.items.map((i) => (
              <li key={i}>{i}</li>
            ))}
          </ul>
        </EmptyState>
      </Card>
    </div>
  );
}
