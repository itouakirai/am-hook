#pragma once
#include <algorithm>
#include <cstdint>
#include <limits>
#include <stdexcept>
#include <vector>

namespace MagicAapSpatial::AppleAtmos {
// Discard coordinates refer to decoded time, never the shortened output clock.
struct PresentationDiscard {std::uint64_t offset=0,frames=0;};
class PcmPresentation {
    struct Range {std::uint64_t begin,end;};
    std::vector<Range> ranges_;
public:
    void Add(std::uint64_t origin,PresentationDiscard discard) {
        if(!discard.frames)return;
        constexpr auto maximum=std::numeric_limits<std::uint64_t>::max();
        if(discard.offset>maximum-origin || discard.frames>maximum-origin-discard.offset)
            throw std::invalid_argument("Presentation discard overflow");
        Range range{origin+discard.offset,origin+discard.offset+discard.frames};
        auto first=std::lower_bound(ranges_.begin(),ranges_.end(),range.begin,
            [](const Range& a,std::uint64_t b){return a.end<b;});
        auto last=first;
        while(last!=ranges_.end() && last->begin<=range.end) {
            range.begin=std::min(range.begin,last->begin);range.end=std::max(range.end,last->end);++last;
        }
        first=ranges_.erase(first,last);ranges_.insert(first,range);
    }
    bool Keep(std::uint64_t frame) {
        while(!ranges_.empty() && ranges_.front().end<=frame)ranges_.erase(ranges_.begin());
        return ranges_.empty() || frame<ranges_.front().begin;
    }
};
}
