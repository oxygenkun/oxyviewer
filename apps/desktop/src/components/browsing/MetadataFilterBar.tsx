import { Check, Star } from "lucide-react";
import type { CSSProperties, ReactNode } from "react";
import { PickFlagIcon } from "@/components/common/PickFlagIcon";
import type { MessageKey } from "@/lib/i18n";
import type { AssetMarkingFilters, PickLabel } from "@/types";

const ratings = [1, 2, 3, 4, 5] as const;
const colorLabels = ["Red", "Yellow", "Green", "Blue", "Purple"] as const;
const pickLabels: Array<[PickLabel, MessageKey]> = [
  ["accepted", "flagAccepted"],
  ["pending", "flagPending"],
  ["rejected", "flagRejected"],
];

interface MetadataFilterBarProps {
  filters: AssetMarkingFilters;
  onChange: (filters: AssetMarkingFilters) => void;
  t: (key: MessageKey) => string;
  beforeRating?: ReactNode;
  children?: ReactNode;
}

function toggle(labels: string[], label: string): string[] {
  return labels.includes(label) ? labels.filter((entry) => entry !== label) : [...labels, label];
}

export function MetadataFilterBar({ filters, onChange, t, beforeRating, children }: MetadataFilterBarProps) {
  const { minimumRating, colorLabels: selectedColorLabels, pickLabels: selectedPickLabels } = filters;
  return (
    <div className="filterbar">
      <div className="filterbar__controls">
        <div className="filterbar__metadata-filters">
          {beforeRating}
          <div className="filterbar__rating" role="group" aria-label={t("ratingFilter")}>
            {ratings.map((rating) => {
              const active = (minimumRating ?? 0) >= rating;
              return (
                <button
                  key={rating}
                  className="rating__star"
                  onClick={() => onChange({ ...filters, minimumRating: minimumRating === rating ? null : rating })}
                  aria-label={`${rating}★+`}
                  aria-pressed={active}
                  title={`${t("ratingFilter")}: ${rating}★+`}
                >
                  <Star className={active ? "is-filled" : undefined} size={13} />
                </button>
              );
            })}
          </div>
          <div className="filterbar__colors" role="group" aria-label={t("colorFilter")}>
            {colorLabels.map((label) => {
              const active = selectedColorLabels.includes(label);
              return (
                <button
                  key={label}
                  className={active ? "is-active" : ""}
                  style={{ "--filter-color": `var(--label-${label.toLowerCase()})` } as CSSProperties}
                  onClick={() => onChange({ ...filters, colorLabels: toggle(selectedColorLabels, label) })}
                  aria-label={t(label.toLowerCase() as MessageKey)}
                  aria-pressed={active}
                  title={t(label.toLowerCase() as MessageKey)}
                >
                  {active ? <Check size={9} strokeWidth={3} /> : null}
                </button>
              );
            })}
          </div>
          <div className="filterbar__flags" role="group" aria-label={t("flagFilter")}>
            {pickLabels.map(([value, label]) => {
              const active = selectedPickLabels.includes(value);
              return (
                <button
                  key={value}
                  className={`filterbar__flag filterbar__flag--${value}${active ? " is-active" : ""}`}
                  onClick={() => onChange({ ...filters, pickLabels: toggle(selectedPickLabels, value) })}
                  aria-label={t(label)}
                  aria-pressed={active}
                  title={`${t("flagFilter")}: ${t(label)}`}
                >
                  <PickFlagIcon value={value} size={13} />
                </button>
              );
            })}
          </div>
        </div>
        {children}
      </div>
    </div>
  );
}
