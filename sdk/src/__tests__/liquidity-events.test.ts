import {
  parsePoolCreatedEvent,
  parsePoolInitializedEvent,
  type SorobanEvent,
} from "../events";

const event = (topic: string[], value: unknown): SorobanEvent => ({
  ledger: 77,
  contractId: "CLIQUIDITY",
  topic,
  value,
});

describe("liquidity pool setup event parsers", () => {
  it("parses PoolCreated", () => {
    expect(
      parsePoolCreatedEvent(
        event(["PoolCreated"], {
          outcome_a: 1,
          outcome_b: 2,
          token_a: "CTOKENA",
          token_b: "CTOKENB",
        }),
      ),
    ).toEqual({ outcomeA: 1, outcomeB: 2, tokenA: "CTOKENA", tokenB: "CTOKENB" });
  });

  it("parses PoolInitialized", () => {
    expect(
      parsePoolInitializedEvent(
        event(["PoolInitialized"], { outcome_a: 1, outcome_b: 2, fee_bps: 30 }),
      ),
    ).toEqual({ outcomeA: 1, outcomeB: 2, feeBps: 30 });
  });

  it("accepts u32 fields decoded as bigint", () => {
    expect(
      parsePoolInitializedEvent(
        event(["PoolInitialized"], { outcome_a: 3n, outcome_b: 5n, fee_bps: 0n }),
      ),
    ).toEqual({ outcomeA: 3, outcomeB: 5, feeBps: 0 });
  });

  it("returns null for another topic", () => {
    const created = { outcome_a: 1, outcome_b: 2, token_a: "CTOKENA", token_b: "CTOKENB" };
    expect(parsePoolCreatedEvent(event(["PoolInitialized"], created))).toBeNull();
    expect(
      parsePoolInitializedEvent(event(["PoolCreated"], { outcome_a: 1, outcome_b: 2, fee_bps: 30 })),
    ).toBeNull();
  });

  it("returns null for malformed payloads", () => {
    expect(parsePoolCreatedEvent(event(["PoolCreated"], [1, 2, "CTOKENA", "CTOKENB"]))).toBeNull();
    expect(
      parsePoolCreatedEvent(event(["PoolCreated"], { outcome_a: 1, outcome_b: 2, token_a: "CTOKENA" })),
    ).toBeNull();
    expect(
      parsePoolCreatedEvent(
        event(["PoolCreated"], { outcome_a: "x", outcome_b: 2, token_a: "CTOKENA", token_b: "CTOKENB" }),
      ),
    ).toBeNull();
    expect(
      parsePoolInitializedEvent(event(["PoolInitialized"], { outcome_a: 1, outcome_b: 2 })),
    ).toBeNull();
  });
});
