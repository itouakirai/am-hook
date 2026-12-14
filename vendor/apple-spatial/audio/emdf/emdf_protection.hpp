#pragma once
#include "emdf.hpp"

namespace MagicAapSpatial::AppleEmdf {
using Digest=std::array<std::uint8_t,32>;
struct ProtectionKey {std::uint64_t id=0;std::vector<std::uint8_t> bytes;};
// Byte sequence must already be normalized by evobh_pack and its unaligned
// byte exclusion step. Passing the raw syncframe here is incorrect.
Digest PrimaryDigest(std::span<const std::uint8_t> normalizedBase,
                     std::span<const std::uint8_t> body,const Container& parsed,
                     const ProtectionKey& key);
enum class PrimaryStatus {Match,Mismatch,Absent};
struct PrimaryVerification {PrimaryStatus status;Digest digest;bool secondaryRequired;};
PrimaryVerification VerifyPrimary(std::span<const std::uint8_t> normalizedBase,
                                  std::span<const std::uint8_t> body,const Container& parsed,
                                  const ProtectionKey& key);
// ACDDPAtmosDecoder::Initialize uses evod_query_mem's 368-byte state.
// evo_init only enables history storage above 368 bytes, so this decoder
// accepts the primary tag and does not require the secondary history tag.
enum class DecoderProtectionStatus {Accepted, Missing, Mismatch};
DecoderProtectionStatus VerifyAtmosDecoderProtection(std::span<const std::uint8_t> normalizedBase,
                                  std::span<const std::uint8_t> body,const Container& parsed,
                                  const ProtectionKey& key);
// Caller supplies the native configuration's history capacity; no guessed
// default. Reset at stream/key changes. This layer does not normalize frames.
class ProtectionHistory {
public:
    explicit ProtectionHistory(std::size_t capacity);
    void Reset();
    enum class Status {Absent, PrimaryOnly, SecondaryOnly, Both, Mismatch};
    Status Verify(std::span<const std::uint8_t> normalizedBase,
                  std::span<const std::uint8_t> body,const Container& parsed,
                  const ProtectionKey& key);
private:
    std::vector<Digest> history_;
    std::size_t write_=0,count_=0;
};
}
