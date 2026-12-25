import assert from "node:assert/strict";
import test from "node:test";
import { selectNotice } from "../src/lib/notice.ts";

const base = {
  elevating: false,
  needsAdmin: false,
  elevateError: null,
  dataDirError: null,
  quarantinedDir: null,
  dismissedQuarantined: null,
  missingPawnio: false,
  noTempBanner: false,
  dismissed: new Set(),
};

test("elevateError is ignored once needsAdmin becomes false", () => {
  const err = { status: "cancelled", code: null, detail: null };
  assert.equal(
    selectNotice({ ...base, needsAdmin: false, elevateError: err }),
    null,
  );
  assert.deepEqual(
    selectNotice({
      ...base,
      needsAdmin: false,
      elevateError: err,
      dataDirError: "folder is a link",
    }),
    { kind: "trust", showAction: false, detail: "folder is a link" },
  );
});

test("dismissing admin does not hide trust, pawnio, or notemp notices", () => {
  const dismissed = new Set(["admin"]);
  assert.equal(selectNotice({ ...base, needsAdmin: true, dismissed }), null);
  assert.deepEqual(
    selectNotice({
      ...base,
      needsAdmin: false,
      dataDirError: "nested too deep",
      dismissed,
    }),
    { kind: "trust", showAction: false, detail: "nested too deep" },
  );
  assert.deepEqual(
    selectNotice({ ...base, missingPawnio: true, dismissed }),
    { kind: "pawnio", showAction: false },
  );
  assert.deepEqual(
    selectNotice({ ...base, noTempBanner: true, dismissed }),
    { kind: "notemp", showAction: false },
  );
});

test("elevating takes priority even when admin was dismissed", () => {
  assert.deepEqual(
    selectNotice({
      ...base,
      elevating: true,
      needsAdmin: true,
      dismissed: new Set(["admin"]),
    }),
    { kind: "admin", showAction: true, error: null },
  );
});

test("priority order is admin > trust > quarantined > pawnio > notemp", () => {
  assert.equal(
    selectNotice({
      ...base,
      needsAdmin: true,
      dataDirError: "bad",
      quarantinedDir: "SysVane.untrusted-20261226-003500",
      missingPawnio: true,
      noTempBanner: true,
    })?.kind,
    "admin",
  );
  assert.equal(
    selectNotice({
      ...base,
      dataDirError: "bad",
      quarantinedDir: "SysVane.untrusted-20261226-003500",
      missingPawnio: true,
      noTempBanner: true,
    })?.kind,
    "trust",
  );
  assert.deepEqual(
    selectNotice({
      ...base,
      quarantinedDir: "SysVane.untrusted-20261226-003500",
      missingPawnio: true,
      noTempBanner: true,
    }),
    { kind: "quarantined", showAction: false, name: "SysVane.untrusted-20261226-003500" },
  );
  assert.equal(
    selectNotice({
      ...base,
      quarantinedDir: "SysVane.untrusted-20261226-003500",
      dismissedQuarantined: "SysVane.untrusted-20261226-003500",
      missingPawnio: true,
      noTempBanner: true,
    })?.kind,
    "pawnio",
  );
  assert.deepEqual(
    selectNotice({
      ...base,
      quarantinedDir: "SysVane.untrusted-20261226-009999",
      dismissedQuarantined: "SysVane.untrusted-20261226-003500",
      missingPawnio: true,
      noTempBanner: true,
    }),
    { kind: "quarantined", showAction: false, name: "SysVane.untrusted-20261226-009999" },
  );
  assert.equal(
    selectNotice({
      ...base,
      noTempBanner: true,
    })?.kind,
    "notemp",
  );
});
