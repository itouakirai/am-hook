#pragma once
#include <algorithm>
#include <cstdint>
#include <limits>
#include <span>
#include <stdexcept>
#include <vector>

namespace MagicAapSpatial::AppleEmdf {
struct ExcludedBits {std::size_t first=0,last=0;}; // Inclusive endpoints.
struct ExcludedBytes {std::size_t first=0,end=0;}; // Exclusive end.
// evobh_pack 0x3925b8, for network-order input/output. This is only the
// packing operation: callers must provide ALL decoder-derived exclusions.
inline std::vector<std::uint8_t> PackProtectedBase(std::span<const std::uint8_t> frame,
                                                  std::span<const ExcludedBits> excluded) {
    constexpr std::size_t kMaxRanges=32,kWordBits=16,kHalfWordBits=8;
    if(frame.size()%2 || frame.size()>std::numeric_limits<std::size_t>::max()/8)
        throw std::invalid_argument("Protected base must contain whole 16-bit words");
    if(excluded.size()>kMaxRanges)throw std::invalid_argument("Too many base exclusions");
    std::vector<ExcludedBits> ranges;
    for(const auto range:excluded) {
        if(range.first>range.last || range.last>=frame.size()*8)
            throw std::invalid_argument("Invalid protected base bit exclusion");
        const auto at=std::lower_bound(ranges.begin(),ranges.end(),range.first,
            [](const auto& existing,std::size_t start){return existing.first<start;});
        // evobh_end_excluded_segment ignores an already registered start.
        if(at==ranges.end() || at->first!=range.first)ranges.insert(at,range);
    }
    for(unsigned i=1;i<ranges.size();++i)
        if(ranges[i].first<=ranges[i-1].last)throw std::invalid_argument("Overlapping base exclusions");
    std::vector<std::uint8_t> output(frame.size(),0);
    std::size_t written=0,range=0;
    for(std::size_t bit=0;bit<frame.size()*8;) {
        if(range<ranges.size() && bit==ranges[range].first) {
            bit=ranges[range++].last+1;continue;
        }
        output[written/8]|=((frame[bit/8]>>(7-bit%8))&1)<<(7-written%8);
        ++written;++bit;
    }
    // Instructions 0x3928b4..0x392954 add the partial-word bit count to
    // itself, emit a word only if >=16, then report whole words. Thus 1..7
    // remaining bits are omitted; 8..15 are emitted with low zero padding.
    const auto words=written/kWordBits+(written%kWordBits>=kHalfWordBits);
    output.resize(words*2);return output;
}
// evo_calculate_unalignedbytes_hmac 0x603fc0 feeds the intervals between
// byte exclusions into HMAC. Concatenation is equivalent to those updates.
inline std::vector<std::uint8_t> RemoveProtectedByteRanges(std::span<const std::uint8_t> packed,
                                                         std::span<const ExcludedBytes> excluded) {
    if(excluded.size()>6)throw std::invalid_argument("Too many unaligned byte exclusions");
    std::size_t cursor=0;
    std::vector<std::uint8_t> output;output.reserve(packed.size());
    for(const auto range:excluded) {
        if(range.first<cursor || range.end<range.first || range.end>packed.size())
            throw std::invalid_argument("Invalid unaligned byte exclusion");
        output.insert(output.end(),packed.begin()+cursor,packed.begin()+range.first);
        cursor=range.end;
    }
    output.insert(output.end(),packed.begin()+cursor,packed.end());return output;
}
}
