import {
  parseGovernorDeployedEvent,
  SorobanEvent,
} from "../events";

function event(topic: string[], value: unknown): SorobanEvent {
  return { ledger: 1, contractId: "CFACTORY", topic, value };
}

describe("GovernorDeployed event parser (#1806)", () => {
  it("parses GovernorDeployed", () => {
    expect(
      parseGovernorDeployedEvent(
        event(["GovernorDeployed", "GDEPLOYER"], {
          id: "42",
          governor: "CGOVERNOR",
          timelock: "CTIMELOCK",
          token_votes: "CTOKENVOTES",
          deployer: "GDEPLOYER",
          timestamp: "1704067200",
        })
      )
    ).toEqual({
      id: 42n,
      governor: "CGOVERNOR",
      timelock: "CTIMELOCK",
      tokenVotes: "CTOKENVOTES",
      deployer: "GDEPLOYER",
      timestamp: 1704067200n,
    });
  });

  it("returns null for wrong topic", () => {
    expect(
      parseGovernorDeployedEvent(
        event(["WrongTopic"], {
          id: "42",
          governor: "CGOVERNOR",
        })
      )
    ).toBeNull();
  });

  it("returns null for invalid data", () => {
    expect(
      parseGovernorDeployedEvent(
        event(["GovernorDeployed"], "not an object")
      )
    ).toBeNull();
  });

  it("returns null for missing required fields", () => {
    expect(
      parseGovernorDeployedEvent(
        event(["GovernorDeployed"], {
          governor: "CGOVERNOR",
        })
      )
    ).toBeNull();
  });
});
