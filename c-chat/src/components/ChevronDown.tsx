// Chevron-down icon: Lucide's `chevron-down` geometry (ISC License) inlined
// as a zero-dependency SVG so the project needs no icon package. Stroke-based
// outline ("hollow" look); color follows `currentColor` — give the parent
// `text-primary` for the blue theme color.

interface ChevronDownProps {
  size?: number;
  className?: string;
}

export default function ChevronDown({ size = 20, className = '' }: ChevronDownProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}
