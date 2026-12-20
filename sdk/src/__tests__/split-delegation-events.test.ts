import {
  parseSplitDelegatedEvent,
  parseSplitUndelegatedEvent,
  parseDelegationRegisteredEvent,
  parseDelegationRevokedEvent,
  parseDelegationDepthLimitUpdatedEvent,
  SorobanEvent,
} from "../events";

function event(topic: string[], value: unknown): SorobanEvent {
  return { ledger: 1, contractId: "CTOKEN", topic, value };
}

describe("split delegation and delegation registry event parsers (#1807)", () => {
  it("parses SplitDelegated", () => {
    expect(
      parseSplitDelegatedEvent(
        event(["SplitDelegated", "GDELEGATOR"], [
          { delegatee: "GDELEGATEE1", bps: 5000 },
          { delegatee: "GDELEGATEE2", bps: 5000 },
        ])
      )
    ).toEqual({
      delegator: "GDELEGATOR",
      splits: [
        { delegatee: "GDELEGATEE1", bps: 5000 },
        { delegatee: "GDELEGATEE2", bps: 5000 },
      ],
    });
  });

  it("parses SplitUndelegated", () => {
    expect(
      parseSplitUndelegatedEvent(
        event(["SplitUndelegated", "GDELEGATOR"], null)
      )
    ).toEqual({
      delegator: "GDELEGATOR",
    });
  });

  it("parses DelegationRegistered", () => {
    expect(
      parseDelegationRegisteredEvent(
        event(["DelegationRegistered", "GDELEGATOR"], [
          "GDELEGATEE",
          "1000",
          2,
        ])
      )
    ).toEqual({
      delegator: "GDELEGATOR",
      delegatee: "GDELEGATEE",
      power: 1000n,
      chainDepth: 2,
    });
  });

  it("parses DelegationRevoked", () => {
    expect(
      parseDelegationRevokedEvent(
        event(["DelegationRevoked", "GDELEGATOR"], [
          "GDELEGATEE",
          12345,
        ])
      )
    ).toEqual({
      delegator: "GDELEGATOR",
      previousDelegatee: "GDELEGATEE",
      atLedger: 12345,
    });
  });

  it("parses DelegationDepthLimitUpdated", () => {
    expect(
      parseDelegationDepthLimitUpdatedEvent(
        event(["DelegationDepthLimitUpdated"], [5, 10])
      )
    ).toEqual({
      oldLimit: 5,
      newLimit: 10,
    });
  });

  it("returns null for wrong topic", () => {
    expect(parseSplitDelegatedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseSplitUndelegatedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseDelegationRegisteredEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseDelegationRevokedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseDelegationDepthLimitUpdatedEvent(event(["WrongTopic"], []))).toBeNull();
  });

  it("returns null for invalid data", () => {
    expect(parseSplitDelegatedEvent(event(["SplitDelegated"], "not an array"))).toBeNull();
    expect(parseDelegationRegisteredEvent(event(["DelegationRegistered"], []))).toBeNull();
    expect(parseDelegationRevokedEvent(event(["DelegationRevoked"], []))).toBeNull();
    expect(parseDelegationDepthLimitUpdatedEvent(event(["DelegationDepthLimitUpdated"], []))).toBeNull();
  });
});
