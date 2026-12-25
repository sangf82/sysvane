export type NoticeKind = "admin" | "trust" | "quarantined" | "pawnio" | "notemp";

export type ElevateError = {
  status: "cancelled" | "task_failed" | "start_failed" | "kill_failed" | "not_elevated";
  code: number | null;
  detail: string | null;
};

export type NoticeInput = {
  elevating: boolean;
  needsAdmin: boolean;
  elevateError: ElevateError | null;
  dataDirError: string | null;
  quarantinedDir: string | null;
  dismissedQuarantined: string | null;
  missingPawnio: boolean;
  noTempBanner: boolean;
  dismissed: ReadonlySet<NoticeKind>;
};

export type NoticeChoice =
  | { kind: "admin"; showAction: true; error: ElevateError | null }
  | { kind: "trust"; showAction: false; detail: string }
  | { kind: "quarantined"; showAction: false; name: string }
  | { kind: "pawnio"; showAction: false }
  | { kind: "notemp"; showAction: false };

/** Picks the highest-priority visible banner notice.
 *  - `elevateError` is only considered while `needsAdmin` is still true.
 *  - Dismissing one kind never hides another kind. */
export function selectNotice(input: NoticeInput): NoticeChoice | null {
  if (input.elevating) {
    return { kind: "admin", showAction: true, error: null };
  }
  if (input.needsAdmin) {
    if (input.dismissed.has("admin")) return null;
    return { kind: "admin", showAction: true, error: input.elevateError };
  }
  if (input.dataDirError && !input.dismissed.has("trust")) {
    return { kind: "trust", showAction: false, detail: input.dataDirError };
  }
  if (input.quarantinedDir && input.quarantinedDir !== input.dismissedQuarantined) {
    return { kind: "quarantined", showAction: false, name: input.quarantinedDir };
  }
  if (input.missingPawnio && !input.dismissed.has("pawnio")) {
    return { kind: "pawnio", showAction: false };
  }
  if (input.noTempBanner && !input.dismissed.has("notemp")) {
    return { kind: "notemp", showAction: false };
  }
  return null;
}
