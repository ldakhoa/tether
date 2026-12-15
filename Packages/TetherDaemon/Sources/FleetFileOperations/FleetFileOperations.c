#include "FleetFileOperations.h"

#include <stdint.h>
#include <removefile.h>

// Some SDKs ship removefile.h without exposing it through Swift's Darwin module.
// Keep traversal anchored to the verified directory descriptor on every SDK.
int FleetRemoveContents(int directory) {
    return removefileat(directory, ".", (removefile_state_t)0, REMOVEFILE_RECURSIVE | REMOVEFILE_KEEP_PARENT);
}
