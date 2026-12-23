import crypto from "crypto";
import { Keypair } from "@stellar/stellar-sdk";
import { sep53DigestSync, canonicalSignalPayload as sdkCanonicalSignalPayload } from "@nebgov/sdk";

/**
 * A real cryptographic check, not merely trusting the submitted address —
 * see `backend/src/routes/auth.ts`'s `/login`, which accepts a bare
 * `wallet_address` with no signature verification at all. Signaling
 * integrity depends on this actually being checked.
 */
export interface SignalVotePayload {
  pollId: number;
  choiceIndex: number;
  voterAddress: string;
  nonce: string;
}

/**
 * Canonical, unambiguous hex digest for a signaling vote:
 * hex(SHA256("nebgov-signal" || poll_id || choice || voter_address ||
 * nonce)). Fields are joined with "|" separators so no field boundary can be
 * ambiguously reinterpreted (e.g. pollId=1,choice=23 vs pollId=12,choice=3).
 *
 * Returned as a **hex string**, not raw digest bytes — a wallet extension's
 * SEP-43 `signMessage(message: string)` only accepts a string. This hex
 * string is the *message* both signing paths hand to the signing step below
 * (sep53DigestSync), not the final signed bytes — see that function's comment
 * for why a raw sign of this string directly would silently reject every
 * real wallet-signed vote.
 *
 * Re-exported from @nebgov/sdk for convenience.
 */
export { canonicalSignalPayload } from "@nebgov/sdk";

/**
 * Re-exported SEP-53 digest from @nebgov/sdk.
 * See {@link sep53DigestSync} documentation in the SDK for details.
 */
export { sep53DigestSync as sep53Digest } from "@nebgov/sdk";

/**
 * Verifies `signature` (base64) was produced by `payload.voterAddress`'s
 * Stellar keypair SEP-53-signing `canonicalSignalPayload(payload)`. Returns
 * false (never throws) for any malformed address, signature, or
 * verification failure, so callers can treat this as a simple boolean gate.
 */
export function verifySignalVote(payload: SignalVotePayload, signatureBase64: string): boolean {
  try {
    const digestHex = sdkCanonicalSignalPayload(payload);
    const signature = Buffer.from(signatureBase64, "base64");
    const keypair = Keypair.fromPublicKey(payload.voterAddress);
    return keypair.verify(sep53DigestSync(digestHex), signature);
  } catch {
    return false;
  }
}
