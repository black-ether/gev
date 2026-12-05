// Sample TSX fixture for rrg tier-1 tests.

import React from "react";

/** Props for the greeting card. */
export interface CardProps {
  title: string;
  count: number;
}

export function Card({ title, count }: CardProps) {
  return (
    <article className="card">
      <header>
        <h2>{title}</h2>
      </header>
      <p>
        You have {count} messages.
      </p>
      <Badge label="new" />
    </article>
  );
}

export const Badge = ({ label }: { label: string }) => {
  return <span className="badge">{label}</span>;
};
