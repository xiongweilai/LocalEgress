/**
 * L — the leak repair handbook, one card per probe. Pure specification only: the view renders the words,
 * the service still owns every action, and each row is judged and re-checked on its own (L5).
 */
import type { ConfigDto, StatusSnapshot } from "./ipc";
import type { MessageKey } from "./i18n";

export type RepairTier = 1 | 2 | 3;
export type RepairAction =
  | "takeover"
  | "patch:j4.1"
  | "patch:j4.3"
  | "compat"
  | "audit"
  | "open-relay"
  /** v6.0.3: a v6 leak on a v4-only tunnel has no in-app fix, so the card hands over a real destination
   *  (Windows' adapter list) instead of a button that would only take over, re-read the same leak and roll back. */
  | "ipv6-guide"
  | "";

export interface RepairCardSpec {
  id: string;
  tier: RepairTier;
  /** j number aligned with Relay Center; empty when there is no j patch for this probe. */
  j: string;
  title: MessageKey;
  what: MessageKey;
  why: MessageKey;
  where: MessageKey;
  act?: MessageKey;
  rollback?: MessageKey;
  chance?: MessageKey;
  action: RepairAction;
  /** L2: a second click is required; L1 acts on the first click. */
  twoStep: boolean;
}

/**
 * The L1/L2/L3 classification — the only place that decides what Local can and cannot fix.
 *
 * `reason` is the machine word the probe row carries (`foreign-fake-ip`, `fake-ip-answered`, …). It is
 * optional because the probe is sometimes judged without its evidence, but when it says the answer came
 * from *another* tunnel's pool, compatibility is not the fix: turning it on here cannot take the lookup
 * back, so the card must point at the competing TUN instead (j4.8 offer / relay center).
 */
export function repairCardFor(
  probe: string,
  status: StatusSnapshot | null | undefined,
  config: ConfigDto | null | undefined,
  reason = "",
): RepairCardSpec {
  if (probe === "p5") {
    return card("p5", 1, "接管", "takeover", false);
  }
  if (probe === "p6") {
    return card("p6", 1, "j4.3", "patch:j4.3", false);
  }
  if (probe === "p7") {
    if (reason === "foreign-fake-ip") {
      return card("p7foreign", 2, "j4.8", "open-relay", false);
    }
    return card("p7", 1, "compat", "compat", false);
  }
  if (probe === "p2") {
    const killOffered = status?.audit?.kill?.state === "offered";
    // 6.0.3: `takeover` used to be the answer here, but a v4-only tunnel cannot clear a v6 leak — the service
    // took over, re-checked, read the same leak and rolled back, so the button looked dead. With no v6 path the
    // card now points at the one place that can actually fix it: the adapter's TCP/IPv6 switch.
    const action: RepairAction = killOffered
      ? "open-relay"
      : config?.ipv6
        ? "patch:j4.1"
        : "ipv6-guide";
    return card("p2", 2, "j4.1 / j4.8", action, action !== "open-relay" && action !== "ipv6-guide");
  }
  if (probe === "upstream") {
    return card("upstream", 3, "", "", false);
  }
  if (probe === "foreign") {
    return card("foreign", 2, "j4.8", "open-relay", false);
  }
  // p1 / p3 / p4 and anything unknown: cannot fix here, teach the three-part way instead (L3/L5).
  return card(probe, 3, "", "", false);
}

function card(
  id: string,
  tier: RepairTier,
  j: string,
  action: RepairAction,
  twoStep: boolean,
): RepairCardSpec {
  return {
    id,
    tier,
    j,
    title: `repair.card.${id}.title` as MessageKey,
    what: `repair.card.${id}.what` as MessageKey,
    why: `repair.card.${id}.why` as MessageKey,
    where: `repair.card.${id}.where` as MessageKey,
    act: ["p2", "p5", "p6", "p7", "p7foreign", "foreign"].includes(id)
      ? (`repair.card.${id}.act` as MessageKey)
      : undefined,
    rollback: ["p2", "p5", "p6", "p7", "p7foreign", "foreign"].includes(id)
      ? (`repair.card.${id}.rollback` as MessageKey)
      : undefined,
    chance: ["p2", "p7foreign", "foreign"].includes(id)
      ? (`repair.card.${id}.chance` as MessageKey)
      : undefined,
    action,
    twoStep,
  };
}

