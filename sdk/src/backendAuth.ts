import { GovernorConfig } from "./types";
import { SignalingError, SignalingErrorCode } from "./errors";

/**
 * BackendAuthClient — manage SEP-53-based wallet login for the backend.
 *
 * The backend auth flow is:
 * 1. Call {@link requestChallenge} with a Stellar public key
 * 2. User signs the returned message with their wallet (SEP-43 signMessage)
 * 3. Call {@link login} with the signature to receive an access token
 * 4. Use {@link refresh} to get a new access token when it expires
 * 5. Call {@link logout} to invalidate the refresh token
 *
 * Access tokens are managed as opaque strings by the caller (typically stored
 * in an Authorization header or cookie). Refresh tokens are stored as httpOnly
 * cookies by the backend and managed transparently by the browser.
 *
 * @example
 * const client = new BackendAuthClient({
 *   governorAddress: "CABC...",
 *   timelockAddress: "CDEF...",
 *   votesAddress: "CGHI...",
 *   backendUrl: "https://api.nebgov.dev",
 *   network: "testnet",
 * });
 *
 * const challenge = await client.requestChallenge(publicKey);
 * const signedMessage = await wallet.signMessage(challenge.message);
 * const { accessToken } = await client.login(signedMessage);
 */
export class BackendAuthClient {
  private readonly config: GovernorConfig;

  constructor(config: GovernorConfig) {
    if (!config.backendUrl) {
      throw new SignalingError(
        SignalingErrorCode.SimulationFailed,
        "BackendAuthClient requires config.backendUrl to be set",
      );
    }
    this.config = config;
  }

  /**
   * Request a login challenge — returns a nonce and message for the user to sign.
   * The message should be signed by the wallet using SEP-43's `signMessage`.
   *
   * @param walletAddress Stellar public key (e.g., "GABC...")
   * @returns Promise of { nonce, message, expires_at }
   * @throws SignalingError if the backend request fails
   */
  async requestChallenge(
    walletAddress: string,
  ): Promise<{ nonce: string; message: string; expires_at: string }> {
    const response = await fetch(`${this.config.backendUrl}/auth/challenge`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
      body: JSON.stringify({ wallet_address: walletAddress }),
    });

    if (!response.ok) {
      throw new SignalingError(
        SignalingErrorCode.SimulationFailed,
        `Challenge request failed: ${response.statusText}`,
      );
    }

    return response.json();
  }

  /**
   * Submit the signed challenge message to receive an access token.
   * This completes the login flow after the user has signed the challenge message.
   *
   * @param walletAddress Stellar public key
   * @param nonce The nonce from the challenge
   * @param signature The signed message (base64), from wallet.signMessage
   * @returns Promise of { accessToken }
   * @throws SignalingError if the login request fails
   */
  async login(
    walletAddress: string,
    nonce: string,
    signature: string,
  ): Promise<{ accessToken: string; user_id: number; wallet_address: string }> {
    const response = await fetch(`${this.config.backendUrl}/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
      body: JSON.stringify({
        wallet_address: walletAddress,
        nonce,
        signature,
      }),
    });

    if (!response.ok) {
      throw new SignalingError(
        SignalingErrorCode.SimulationFailed,
        `Login failed: ${response.statusText}`,
      );
    }

    return response.json();
  }

  /**
   * Refresh the access token using the stored refresh token (httpOnly cookie).
   * Call this when the current access token is about to expire.
   *
   * @returns Promise of { accessToken }
   * @throws SignalingError if the refresh request fails or token is invalid/expired
   */
  async refresh(): Promise<{ accessToken: string }> {
    const response = await fetch(`${this.config.backendUrl}/auth/refresh`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
    });

    if (!response.ok) {
      throw new SignalingError(
        SignalingErrorCode.SimulationFailed,
        `Token refresh failed: ${response.statusText}`,
      );
    }

    return response.json();
  }

  /**
   * Logout — invalidate the refresh token and clear the httpOnly cookie.
   * After calling this, the user is fully logged out and must re-authenticate.
   *
   * @throws SignalingError if the logout request fails
   */
  async logout(): Promise<void> {
    const response = await fetch(`${this.config.backendUrl}/auth/logout`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
    });

    if (!response.ok) {
      throw new SignalingError(
        SignalingErrorCode.SimulationFailed,
        `Logout failed: ${response.statusText}`,
      );
    }
  }
}
