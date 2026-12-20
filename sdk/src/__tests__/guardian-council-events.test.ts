import {
  parseActionProposedEvent,
  parseActionApprovedEvent,
  parseApprovalRevokedEvent,
  parseActionCancelledEvent,
  parseActionExecutedEvent,
  parseMembershipRotatedEvent,
  parseThresholdUpdatedEvent,
  parseActionTtlUpdatedEvent,
  SorobanEvent,
} from "../events";

function event(topic: string[], value: unknown): SorobanEvent {
  return { ledger: 1, contractId: "CTEST", topic, value };
}

describe("guardian council event parsers (#1805)", () => {
  it("parses ActionProposed", () => {
    expect(
      parseActionProposedEvent(
        event(["ActionProposed", "GPROPOSER"], ["123", "UpdateThreshold"])
      )
    ).toEqual({
      actionId: 123n,
      proposer: "GPROPOSER",
      actionKind: "UpdateThreshold",
    });
  });

  it("parses ActionApproved", () => {
    expect(
      parseActionApprovedEvent(
        event(["ActionApproved", "GMEMBER"], ["123", 3])
      )
    ).toEqual({
      actionId: 123n,
      member: "GMEMBER",
      approvalsCount: 3,
    });
  });

  it("parses ApprovalRevoked", () => {
    expect(
      parseApprovalRevokedEvent(
        event(["ApprovalRevoked", "GMEMBER"], "123")
      )
    ).toEqual({
      actionId: 123n,
      member: "GMEMBER",
    });
  });

  it("parses ActionCancelled", () => {
    expect(
      parseActionCancelledEvent(
        event(["ActionCancelled", "GMEMBER"], "123")
      )
    ).toEqual({
      actionId: 123n,
      member: "GMEMBER",
    });
  });

  it("parses ActionExecuted", () => {
    expect(
      parseActionExecutedEvent(
        event(["ActionExecuted"], "123")
      )
    ).toEqual({
      actionId: 123n,
    });
  });

  it("parses MembershipRotated", () => {
    expect(
      parseMembershipRotatedEvent(
        event(["MembershipRotated"], ["GOLD", "GNEW"])
      )
    ).toEqual({
      oldMember: "GOLD",
      newMember: "GNEW",
    });
  });

  it("parses ThresholdUpdated", () => {
    expect(
      parseThresholdUpdatedEvent(
        event(["ThresholdUpdated"], [2, 3])
      )
    ).toEqual({
      oldThreshold: 2,
      newThreshold: 3,
    });
  });

  it("parses ActionTtlUpdated", () => {
    expect(
      parseActionTtlUpdatedEvent(
        event(["ActionTtlUpdated"], [1000, 2000])
      )
    ).toEqual({
      oldTtl: 1000,
      newTtl: 2000,
    });
  });

  it("returns null for wrong topic", () => {
    expect(parseActionProposedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseActionApprovedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseApprovalRevokedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseActionCancelledEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseActionExecutedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseMembershipRotatedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseThresholdUpdatedEvent(event(["WrongTopic"], []))).toBeNull();
    expect(parseActionTtlUpdatedEvent(event(["WrongTopic"], []))).toBeNull();
  });

  it("returns null for invalid data", () => {
    expect(parseActionProposedEvent(event(["ActionProposed"], []))).toBeNull();
    expect(parseActionApprovedEvent(event(["ActionApproved"], []))).toBeNull();
    expect(parseMembershipRotatedEvent(event(["MembershipRotated"], []))).toBeNull();
    expect(parseThresholdUpdatedEvent(event(["ThresholdUpdated"], []))).toBeNull();
    expect(parseActionTtlUpdatedEvent(event(["ActionTtlUpdated"], []))).toBeNull();
  });
});
