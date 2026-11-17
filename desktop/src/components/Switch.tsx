import { Switch as Primitive } from "@animate-ui/react/primitives/base-ui/switch";

/** One switch for the whole app: Animate UI's Base UI switch, styled in styles.css. */
export function Switch({ checked, onChange, label, labelledBy, disabled }: { checked: boolean; onChange: (on: boolean) => void; label: string; labelledBy?: string; disabled?: boolean }) {
  return (
    <Primitive.Root className="switch" checked={checked} onCheckedChange={onChange} aria-label={label} aria-labelledby={labelledBy} disabled={disabled}>
      <Primitive.Thumb className="switch-thumb" />
    </Primitive.Root>
  );
}
