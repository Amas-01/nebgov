import {
  parseAdminProposedEvent,
  parseAdminAcceptedEvent,
  parseAdminChangedEvent,
  parsePauserChangedEvent,
  parseOwnershipProposedEvent,
  parseOwnershipTransferredEvent,
  SorobanEvent,
} from "../events";

function event(topic: string[], value: unknown): SorobanEvent {
  return { ledger: 1, contractId: "CTEST", topic, value };
}

describe("admin and ownership rotation event parsers (#1808)", () => {
  describe("voting-rewards AdminProposed / AdminAccepted", () => {
    it("parses AdminProposed", () => {
      expect(
        parseAdminProposedEvent(
          event(["AdminProposed"], "GNEWADMIN")
        )
      ).toEqual({
        newAdmin: "GNEWADMIN",
      });
    });

    it("parses AdminAccepted", () => {
      expect(
        parseAdminAcceptedEvent(
          event(["AdminAccepted"], "GNEWADMIN")
        )
      ).toEqual({
        newAdmin: "GNEWADMIN",
      });
    });
  });

  describe("signal-anchor / conviction-voting AdminChanged", () => {
    it("parses AdminChanged", () => {
      expect(
        parseAdminChangedEvent(
          event(["AdminChanged"], ["GOLDADMIN", "GNEWADMIN"])
        )
      ).toEqual({
        oldAdmin: "GOLDADMIN",
        newAdmin: "GNEWADMIN",
      });
    });

    it("parses AdminChanged with topic[1] fallback for oldAdmin", () => {
      expect(
        parseAdminChangedEvent(
          event(["AdminChanged", "GOLDADMIN"], [null, "GNEWADMIN"])
        )
      ).toEqual({
        oldAdmin: "GOLDADMIN",
        newAdmin: "GNEWADMIN",
      });
    });
  });

  describe("governor PauserChanged", () => {
    it("parses PauserChanged", () => {
      expect(
        parsePauserChangedEvent(
          event(["PauserChanged"], ["GOLDPAUSER", "GNEWPAUSER"])
        )
      ).toEqual({
        oldPauser: "GOLDPAUSER",
        newPauser: "GNEWPAUSER",
      });
    });
  });

  describe("treasury OwnershipProposed / OwnershipTransferred", () => {
    it("parses OwnershipProposed with array value", () => {
      expect(
        parseOwnershipProposedEvent(
          event(["OwnershipProposed"], ["GNEWOWNER"])
        )
      ).toEqual({
        newOwner: "GNEWOWNER",
      });
    });

    it("parses OwnershipProposed with direct value", () => {
      expect(
        parseOwnershipProposedEvent(
          event(["OwnershipProposed"], "GNEWOWNER")
        )
      ).toEqual({
        newOwner: "GNEWOWNER",
      });
    });

    it("parses OwnershipTransferred with array value", () => {
      expect(
        parseOwnershipTransferredEvent(
          event(["OwnershipTransferred"], ["GNEWOWNER"])
        )
      ).toEqual({
        newOwner: "GNEWOWNER",
      });
    });

    it("parses OwnershipTransferred with direct value", () => {
      expect(
        parseOwnershipTransferredEvent(
          event(["OwnershipTransferred"], "GNEWOWNER")
        )
      ).toEqual({
        newOwner: "GNEWOWNER",
      });
    });
  });

  describe("null returns for wrong topics", () => {
    it("returns null for wrong topics", () => {
      expect(parseAdminProposedEvent(event(["WrongTopic"], ""))).toBeNull();
      expect(parseAdminAcceptedEvent(event(["WrongTopic"], ""))).toBeNull();
      expect(parseAdminChangedEvent(event(["WrongTopic"], []))).toBeNull();
      expect(parsePauserChangedEvent(event(["WrongTopic"], []))).toBeNull();
      expect(parseOwnershipProposedEvent(event(["WrongTopic"], ""))).toBeNull();
      expect(parseOwnershipTransferredEvent(event(["WrongTopic"], ""))).toBeNull();
    });

    it("returns null for invalid data", () => {
      expect(parseAdminChangedEvent(event(["AdminChanged"], []))).toBeNull();
      expect(parsePauserChangedEvent(event(["PauserChanged"], []))).toBeNull();
    });
  });
});
