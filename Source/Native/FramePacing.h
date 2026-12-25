#pragma once

#include <algorithm>
#include <cstdint>

namespace pane {

// Keep one source image until its successor arrives. A quiet source must also
// get a final presentation without another call from the capture thread.
struct HeldImage {
    int64_t sequence{}, captured{}, due{};
    int slot{};

    bool canInterpolate(int64_t nextSequence, int64_t nextCapture) const {
        return sequence > 0 && nextSequence > sequence && nextSequence - sequence == 1
            && nextCapture > captured;
    }
};

inline int64_t idleDelay(int64_t frequency, int fps) {
    return (frequency * 2 + fps - 1) / fps;
}

// QPC ticks per frame need not be integral. Carry the remainder so a long
// session does not gradually outrun the source or the display.
class FramePacing {
    const int64_t rate;
    const int64_t whole, fraction;
    int64_t remainder{};
    int64_t next{}, debt{};
    bool smooth;

    void reset(int64_t time) {
        next = time;
        remainder = 0;
        debt = 0;
    }
public:
    FramePacing(int64_t frequency, int fps, int factor, bool smoothRecovery = false)
        : rate(int64_t(fps) * factor), whole(std::max<int64_t>(1, frequency / rate)),
          fraction(frequency % rate), smooth(smoothRecovery) {}

    int64_t deadline() const { return next; }
    void start(int64_t now, bool discontinuity) {
        if (!next || discontinuity || now - next >= whole) reset(now);
    }

    // Called after waits and locks. Never discard an original to catch up.
    // In a late interpolated group keep at least its most recent image.
    int recover(int64_t now, int index, int count) {
        const auto late = now - next;
        // A single brief stall should not throw away the next interpolated
        // frame. Repay it gradually. For sustained overload use normal drops.
        if (smooth && late >= whole / 2 && late < whole + whole/2 && !debt) {
            reset(now);
            debt = late;
            return index;
        }
        if (late < whole) return index;
        reset(now);
        return index == 0 ? 0 : index + int(std::min<int64_t>(late / whole, count - index - 1));
    }

    void advance(int64_t presented) {
        // A delayed Present must not be followed by a burst of immediate flips.
        if (presented - next >= whole) {
            const auto lag = presented - next;
            reset(presented);
            if (smooth && lag < whole * 4) debt = lag;
        }
        const auto correction = std::min(debt, whole / 16);
        next += whole - correction;
        debt -= correction;
        remainder += fraction;
        if (remainder >= rate) {
            ++next;
            remainder -= rate;
        }
    }
};

} // namespace pane
