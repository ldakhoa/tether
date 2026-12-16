"""Require positive Swift Testing evidence for the Fleet simulator CI job."""

import sys
import xml.etree.ElementTree as ET
from collections import Counter

# A successful swift test exit can include disabled suites or an empty filter.
# Keep this list independent of the sources and of the runner's total count.
REQUIRED = {
    "TetherSimulatorTests.SimulatorClipboardTests": (
        "syncsUnlessThePreferenceSaysNot()",
        "ambiguousPreferenceCannotAuthorizeWorkerClipboardAccess(_:)",
        "writesOnlyWhileTheMacIsNotSyncing()",
    ),
    "TetherDaemonTests.DaemonShutdownTests": (
        "enablingSyncAfterAdmissionStopsTheGenerationAndBlocksReplenishment()",
        "normalRetirementCancelsOnlyItsOwnMonitor()",
        "stoppedBeforeBootNeverStartsAProvider()",
        "stoppingJoinsACancelledProviderEvenWhenItSwallowsCancellation()",
        "shutdownNeverMasksAProviderFailure()",
    ),
    "TetherDaemonTests.FleetSimulatorSlotLiveTests": (
        "provisionsAndRetiresInAPrivateSet()",
    ),
    "TetherDaemonTests.FleetSimulatorSlotTests": (
        "aReplacementDirectoryCannotStandInForTheProvisioningMarker()",
        "changedIdentityRefusesDeletionAndStaysHidden()",
        "deletionRequiresAcknowledgementAndFreshInventory(loseReply:)",
        "incompatibleCatalogEntriesNeverCreateAnything()",
        "interruptedProvisioningBlocksTheNextWorkerEvenWithoutInventory()",
        "interruptedRemovalWaitKeepsMarkerAndDoesNotRepeatDeletion(cancel:)",
        "killedWorkerLeavesAnEmptySetQuarantined()",
        "lateProviderCleanupStillRequiresBothOriginalDirectories()",
        "pasteboardChangesBlockBootAndSessionButNeverCleanup()",
        "privacyMustSurviveUntilRetirement(changeMarker:)",
        "privateSetRejectsConcurrentWorkersAndSymlinks()",
        "redirectedSimulatorDataBlocksUseAndDeletion()",
        "removingParentAloneCannotConfirmDataRemoval()",
        "renamedSimulatorDoesNotProveRetirement()",
        "replacedSimulatorDirectoryBlocksUseAndDeletion()",
        "retryAfterDeletionOnlyConfirmsTheOriginalEmptySet()",
        "substitutedMarkerCannotDeleteAnotherDirectory()",
        "unavailableSimulatorAndReplacedSetBlockRecovery()",
        "unlistedDeviceAfterProvisioningBlocksClaimsButAllowsCleanup()",
        "unrelatedDevicesRemainHiddenAndUntouched()",
    ),
    "TetherDaemonTests.FleetWorkerPoolTests": (
        "concurrentReservationsAndStaleRelease()",
        "failedPreflightDoesNotConsumeTheLastSlot()",
        "interruptedPreparationDoesNotPublishOrDestroyCapacity()",
        "movedOccupancyStillFencesItsStateAfterProcessLoss()",
        "orphanBeforeGuestCreationBlocksOnlyItsOriginalState()",
        "processLossBetweenReservationAndProviderSetupKeepsCapacityClosed()",
        "refusesPublicDirectoriesAndSymlinks()",
        "replacedStateAndMissingOrAlteredRecordBlockRelease()",
        "unconfirmedExitAndUnexpectedContentBlockReuse()",
    ),
}


def check(reports):
    passed = Counter()
    for report in reports:
        for case in ET.parse(report).iter("testcase"):
            key = (case.get("classname"), case.get("name"))
            if key[1] not in REQUIRED.get(key[0], ()):
                continue
            if any(child.tag in ("skipped", "failure", "error") for child in case):
                raise ValueError(f"Incomplete {key[0]}.{key[1]}")
            passed[key] += 1
    for suite, names in REQUIRED.items():
        for name in names:
            if passed[suite, name] != 1:
                raise ValueError(f"Expected one successful {suite}.{name}")


if __name__ == "__main__":
    check(sys.argv[1:])
    for suite, names in REQUIRED.items():
        print(f"{suite} verified {len(names)} of {len(names)} required")
