import { BackendAuthClient } from "../backendAuth";
import { SignalingError, SignalingErrorCode } from "../errors";

describe("BackendAuthClient", () => {
  const mockConfig = {
    governorAddress: "CABC",
    timelockAddress: "CDEF",
    votesAddress: "CGHI",
    backendUrl: "https://api.test",
    network: "testnet" as const,
  };

  let fetchMock: jest.MockedFunction<typeof global.fetch>;

  beforeEach(() => {
    fetchMock = jest.fn();
    global.fetch = fetchMock;
  });

  afterEach(() => {
    jest.restoreAllMocks();
  });

  it("throws if backendUrl is missing", () => {
    expect(() => {
      new BackendAuthClient({
        ...mockConfig,
        backendUrl: undefined,
      });
    }).toThrow();
  });

  it("requests a challenge", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        nonce: "abc123",
        message: "Sign me",
        expires_at: "2026-12-18T00:00:00Z",
      }),
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    const result = await client.requestChallenge("GUSER");

    expect(result).toEqual({
      nonce: "abc123",
      message: "Sign me",
      expires_at: "2026-12-18T00:00:00Z",
    });
    expect(fetchMock).toHaveBeenCalledWith("https://api.test/auth/challenge", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
      body: JSON.stringify({ wallet_address: "GUSER" }),
    });
  });

  it("throws on challenge failure", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: false,
      statusText: "Bad Request",
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    await expect(client.requestChallenge("GUSER")).rejects.toThrow(SignalingError);
  });

  it("logs in with a signature", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        accessToken: "token123",
        user_id: 42,
        wallet_address: "GUSER",
      }),
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    const result = await client.login("GUSER", "nonce123", "sig456");

    expect(result).toEqual({
      accessToken: "token123",
      user_id: 42,
      wallet_address: "GUSER",
    });
    expect(fetchMock).toHaveBeenCalledWith("https://api.test/auth/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
      body: JSON.stringify({
        wallet_address: "GUSER",
        nonce: "nonce123",
        signature: "sig456",
      }),
    });
  });

  it("throws on login failure", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: false,
      statusText: "Unauthorized",
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    await expect(client.login("GUSER", "bad", "sig")).rejects.toThrow(SignalingError);
  });

  it("refreshes the access token", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ accessToken: "newToken" }),
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    const result = await client.refresh();

    expect(result).toEqual({ accessToken: "newToken" });
    expect(fetchMock).toHaveBeenCalledWith("https://api.test/auth/refresh", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
    });
  });

  it("throws on refresh failure", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: false,
      statusText: "Unauthorized",
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    await expect(client.refresh()).rejects.toThrow(SignalingError);
  });

  it("logs out", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ message: "Logged out" }),
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    await client.logout();

    expect(fetchMock).toHaveBeenCalledWith("https://api.test/auth/logout", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
    });
  });

  it("throws on logout failure", async () => {
    fetchMock.mockResolvedValueOnce({
      ok: false,
      statusText: "Internal Server Error",
    } as Response);

    const client = new BackendAuthClient(mockConfig);
    await expect(client.logout()).rejects.toThrow(SignalingError);
  });
});
