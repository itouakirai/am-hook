#include "emdf_protection.hpp"
#include "sha256.h"
namespace MagicAapSpatial::AppleEmdf {
namespace {
struct Hash {
    SHA256_CTX inner{},outer{};
    void Update(std::span<const std::uint8_t> bytes){sha256_update(&inner,bytes.data(),bytes.size());}
    void Finish(Digest& digest){
        sha256_final(&inner,digest.data());
        sha256_update(&outer,digest.data(),digest.size());
        sha256_final(&outer,digest.data());
    }
};
std::array<std::uint8_t,32> DefaultKey() {
    // AudioCodecs hmac_obf_sha256_init 0x39a008: decode hex and XOR 0x7a.
    constexpr char encoded[]="2c16951c38232060d8975aa6cbdc54813142dc269dcc5d437697206c93871de4";
    auto nibble=[](char c){return unsigned(c<='9'?c-'0':c-'a'+10);};
    std::array<std::uint8_t,32> key;
    for(unsigned i=0;i<key.size();++i)key[i]=std::uint8_t(((nibble(encoded[2*i])<<4)|nibble(encoded[2*i+1]))^0x7a);
    return key;
}
void Init(Hash& state,const ProtectionKey& entry) {
    const auto fallback=DefaultKey();
    const std::span<const std::uint8_t> key=entry.id==0 && entry.bytes.empty()?std::span(fallback):std::span(entry.bytes);
    std::array<uint8_t,64> pad{};
    if(key.size()>pad.size()){
        SHA256_CTX hash;sha256_init(&hash);sha256_update(&hash,key.data(),key.size());sha256_final(&hash,pad.data());
    }else std::copy(key.begin(),key.end(),pad.begin());
    for(auto& byte:pad)byte^=0x36;
    sha256_init(&state.inner);state.Update(pad);
    for(auto& byte:pad)byte^=0x36^0x5c;
    sha256_init(&state.outer);sha256_update(&state.outer,pad.data(),pad.size());
}
bool Matches(std::span<const std::uint8_t> expected,const Digest& digest) {
    if(expected.size()>digest.size())throw std::invalid_argument("Oversized EMDF protection");
    unsigned difference=0;for(unsigned i=0;i<expected.size();++i)difference|=expected[i]^digest[i];
    return !expected.empty() && !difference;
}
}
Digest PrimaryDigest(std::span<const std::uint8_t> normalizedBase,std::span<const std::uint8_t> body,
                     const Container& parsed,const ProtectionKey& entry) {
    if(entry.id!=parsed.keyId)throw std::invalid_argument("EMDF key ID mismatch");
    if(body.size()>std::numeric_limits<std::size_t>::max()/8)throw std::invalid_argument("EMDF body too large");
    const auto count=parsed.protection[0].size()+parsed.protection[1].size();
    const auto start=parsed.protectionBitOffset;
    if(start>body.size()*8 || count>(body.size()*8-start)/8)
        throw std::invalid_argument("EMDF protection lies outside body");
    // The native parser zeroes both protection fields before hashing the
    // complete body, preserving other bits in the first and last bytes.
    std::vector<std::uint8_t> cleared(body.begin(),body.end());
    for(std::size_t bit=start;bit<start+count*8;++bit)cleared[bit/8]&=std::uint8_t(~(1u<<(7-bit%8)));
    Hash state;Init(state,entry);
    state.Update(normalizedBase);state.Update(cleared);Digest output;
    state.Finish(output);return output;
}
PrimaryVerification VerifyPrimary(std::span<const std::uint8_t> normalizedBase,std::span<const std::uint8_t> body,
                                  const Container& parsed,const ProtectionKey& key) {
    const auto digest=PrimaryDigest(normalizedBase,body,parsed,key);
    const auto& expected=parsed.protection[0];
    const bool matches=Matches(expected,digest);
    return {expected.empty()?PrimaryStatus::Absent:matches?PrimaryStatus::Match:PrimaryStatus::Mismatch,
            digest,!parsed.protection[1].empty()};
}
ProtectionHistory::ProtectionHistory(std::size_t capacity):history_(capacity) {
    if(!capacity)throw std::invalid_argument("EMDF history needs a nonzero capacity");
}
DecoderProtectionStatus VerifyAtmosDecoderProtection(std::span<const std::uint8_t> base,
        std::span<const std::uint8_t> body,const Container& parsed,const ProtectionKey& key) {
    if(parsed.protection[0].empty() && parsed.protection[1].empty())return DecoderProtectionStatus::Missing;
    const auto primary=VerifyPrimary(base,body,parsed,key);
    // Native 0x3a01b4 treats absent primary as matching when another tag is
    // present; its null-history path skips secondary comparison entirely.
    return primary.status==PrimaryStatus::Mismatch?DecoderProtectionStatus::Mismatch:DecoderProtectionStatus::Accepted;
}
void ProtectionHistory::Reset() {write_=count_=0;}
ProtectionHistory::Status ProtectionHistory::Verify(std::span<const std::uint8_t> base,
        std::span<const std::uint8_t> body,const Container& parsed,const ProtectionKey& key) {
    if(parsed.protection[0].empty() && parsed.protection[1].empty())return Status::Absent;
    if(parsed.protection[0].size()>Digest{}.size() || parsed.protection[1].size()>Digest{}.size())
        throw std::invalid_argument("Oversized EMDF protection");
    const auto primary=VerifyPrimary(base,body,parsed,key);
    // 0x3a01b4 inserts even a mismatching primary digest before hashing history.
    // get_rd_ptr walks from the just-written entry backwards (newest first).
    const auto newest=write_;
    history_[write_]=primary.digest;write_=(write_+1)%history_.size();
    count_=std::min(count_+1,history_.size());
    Hash state;Init(state,key);
    for(std::size_t i=0;i<count_;++i)state.Update(history_[(newest+history_.size()-i)%history_.size()]);
    Digest secondary;state.Finish(secondary);
    const bool p=primary.status==PrimaryStatus::Match,s=Matches(parsed.protection[1],secondary);
    return p?(s?Status::Both:Status::PrimaryOnly):(s?Status::SecondaryOnly:Status::Mismatch);
}
}
