"""Require positive Swift Testing evidence for the Fleet simulator CI job."""

import argparse
import xml.etree.ElementTree as ET
from collections import Counter

# A successful swift test exit can include disabled suites or an empty filter.
# Keep this list independent of the sources and of the runner's total count.
CLIPBOARD = {
    "TetherSimulatorTests.SimulatorClipboardTests": (
        "syncsUnlessThePreferenceSaysNot()",
        "ambiguousPreferenceCannotAuthorizeWorkerClipboardAccess(_:)",
        "writesOnlyWhileTheMacIsNotSyncing()",
    ),
}

SIMULATOR = {
    **CLIPBOARD,
    "TetherSimulatorTests.SimulatorReadinessTests": (
        "cancelledCallerSkipsProbe()",
        "cancelledReadinessIsRejected()",
        "dedicatedDisplayCanUseSpareInterfaceTime()",
        "dedicatedScreenCannotRestartTheBudget()",
        "sharedDisplayKeepsItsOwnDeadline()",
        "lateReadinessIsRejected()",
        "retriesWhileBudgetRemains()",
    ),
    "TetherSimulatorTests.AwaitBridgeTests": (
        "aLateCallbackAfterTheTimeoutIsIgnored()",
        "cancelledCallerNeverInvokesTheBridge()",
        "expiredBudgetNeverInvokesTheBridge()",
        "resumesWithTheCallbackResult()",
        "timesOutWhenTheCallbackNeverComes()",
    ),
    "TetherSimulatorTests.SubprocessTests": (
        "aChildExitCannotAuthorizeLatePipeOutput()",
        "cancellationStopsPipesHeldByAHelper()",
        "capturesOutputAndStatus()",
        "expiredBudgetNeverStartsACommand()",
        "inheritedUnreadInputCannotKeepTheCallerWaiting()",
        "largeOutputDoesNotStall()",
        "passesEnvironment()",
        "stopsAtTheTimeout()",
        "writesLargeInputWhileReadingBothStreams()",
    ),
}

SLOTS = {
    "TetherDaemonTests.DaemonShutdownTests": (
        "enablingSyncAfterAdmissionStopsTheGenerationAndBlocksReplenishment()",
        "normalRetirementCancelsOnlyItsOwnMonitor()",
        "pressureRetiresOnlyOnePoolGuestUntilProviderCleanup()",
        "recheckPressureAndProviderBeforeSealingAnUnusedGuest()",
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
        "lateBootCannotPublishAfterRetirement()",
        "lateProviderCleanupStillRequiresBothOriginalDirectories()",
        "lateSessionCannotSurviveRetirement()",
        "lateSessionRechecksPrivacyAndCancellation()",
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
        "pressureLockRequiresTheOriginalPoolAndSlot()",
        "pressureLockSerializesGenerationsWithoutBlockingReservations()",
        "pressureUnlockDoesNotWaitForInheritedDescriptors()",
        "refusesPublicDirectoriesAndSymlinks()",
        "replacedStateAndMissingOrAlteredRecordBlockRelease()",
        "unconfirmedExitAndUnexpectedContentBlockReuse()",
    ),
}


REQUIRED = {**CLIPBOARD, **SLOTS}

EMULATOR = {
    "TetherDaemonTests.FleetEmulatorSlotTests": (
        "freshDeviceNeverAdoptsDeveloperFilesOrReturnsAfterRetirement()",
        "neverBootedWorkersRefuseUnexpectedContent(_:)",
        "unconfirmedRetirementBlocksReplenishment()",
    ),
}

IDENTITY = {
    "TetherCoreTests.DeviceIdentityTests": (
        "bootedReplacementRetiresAnOpenStillInFlight()",
        "cachedSessionRequiresContinuousRegistration(_:)",
        "virtualProofRequiresContinuousByteExactIdentity()",
        "virtualProofTracksStateWithinOneRegistration()",
        "bootExcludesMaintenanceUntilTheBackendReturns(fails:)",
        "caseCollisionCannotFallBackToAnUnrelatedName()",
        "collisionAfterOpenCannotReturnTheOldSession()",
        "delayedShutdownRequiresTheSameRegistrationEvenOnTheSameBackend()",
        "duplicateIDsDoNotChooseTheFirstBackend()",
        "shutdownRequiresContinuousOwnershipDuringClose(_:)",
        "shutdownExcludesOtherWorkUntilTheBackendReturns(fails:)",
    ),
}

LINK = {
    "TetherAgentTests.HubLinkTests": (
        "localProofRejectsConflictsAndCanonicalAliases()",
        "localProofRequiresTheCurrentLinkAndNamedHold()",
        "dedicatedBootChecksTheNamedLeaseAndMacCapacity()",
        "endingAHoldRequiresTheCurrentLinkAndSession(change:)",
        "replacingTheLinkDuringAdmissionPreservesTheUnusedWorker()",
        "membershipChecksCannotCrossAReconnectWithTheSameHostIdentity()",
        "reportsOnlyAdvertisedVirtualFeaturesWithoutOpeningTheDevice()",
    ),
}

LEASES = {
    "TetherRemoteTests.DeviceSessionsAdmissionTests": (
        "agentCapPreservesNamedLeaseDuringDelayedRenewal(local:inventoryPending:)",
        "agentCapSkipsAnOlderNamedLeaseWhenALocalDeviceCanMakeRoom()",
        "idleLocalGuestStaysWhileAnyBrowserIsWatching()",
        "queuedAgentChecksItsDeadlineAfterRegistration()",
        "queuedAgentMustStartBeforeItsDeadline(seconds:named:)",
    ),
    "TetherRemoteTests.HostSessionsTests": (
        "returningAndLeavingAgainInvalidatesTheFirstOffer()",
        "staleTakeoverCannotClaimTheGuest(change:)",
    ),
    "TetherRemoteTests.RemoteToolTests": (
        "browserBootToolJournalsBeforeDispatch(state:)",
    ),
    "TetherRemoteTests.SessionCleanupTests": (
        "browserRestartAndHandoffKeepOriginalBootOwnership(admitted:)",
        "joinedMacLeavesOutsideAndPreexistingBootsRunning()",
        "outsideBootCannotConsumeCapacityOrBeEvicted(emulator:idle:)",
        "renewingAgentKeepsEarlierConfirmationDeadline()",
        "renewingAgentReschedulesExpiryWithoutWakingMembers(local:shorter:)",
        "anotherClaimCannotInvalidateALongFleetBoot()",
        "bootMarkerFollowsColdHoldButClearsAfterWarmRestart(alreadyRunning:)",
        "browserReleaseDuringBootPreservesTheBarrier(alreadyRunning:)",
        "cancelledRenewalCannotExtendTheCurrentLease()",
        "cancelledResourceProbeCannotCommitAdmission(starting:)",
        "changedShutdownJournalBlocksAdmissionAndRemoval(change:)",
        "coldStartCountsBeforeRunningInventory(path:emulator:)",
        "conflictingMarkerAfterClaimPreventsBootAndSurvivesRelease()",
        "delayedLocalCompletionCannotChargeReplacementHold()",
        "delayedShutdownExcludesNewClaims()",
        "delayedTimerCannotAuthorizeAnExpiredStart(restart:)",
        "delayedTimerCannotReviveAnExpiredMember(action:)",
        "delayedTimerCannotReviveAnExpiredWorker()",
        "delayedTimerCannotTransferAnExpiredAgentToASpectator()",
        "delayedTimerCannotTransferAnUnconfirmedExpiredMember()",
        "expiredBootCannotBeAdoptedAfterRestart(released:)",
        "expiredDuringResourceProbeCannotStart()",
        "failedShutdownQuarantinesOnlyThatDevice()",
        "failedShutdownRemainsQuarantinedAcrossRestart()",
        "failedStartJournalPreservesIdleDevice(local:)",
        "firstGrantCancelsWorkerExpiryAndSharedHostsIgnoreIt()",
        "immediateReuseBeforeInventoryRefreshStillTracksTheSecondBoot()",
        "lapsedBootCannotBeReplacedByAnotherStartOrBrowser()",
        "lateCompletionCannotClearExpiredStartBeforeTimer(released:)",
        "lateHeartbeatDuringBootLeavesCleanupToTheMatchingCallback()",
        "processDeathDuringFleetBootFencesOnlyTheStartingDevice()",
        "localAgentReleaseWaitsForBootOnJoinedMac(alreadyRunning:)",
        "processDeathDuringLocalBootOnJoinedMacFencesOnlyTheStartingDevice()",
        "processDeathDuringShutdownLeavesTheDeviceUnavailable()",
        "localStartCannotBorrowAReplacementFleetHold()",
        "queuedAgentCannotStartAfterAccessChanges(replace:)",
        "queuedNamedStartUsesTheSamePersistentBarrier()",
        "releaseDuringFleetBootWaitsForOriginalOwnerBeforeStopping()",
        "releasedFleetStartWithoutCompletionIsQuarantined()",
        "refusedRetryPreservesUnconfirmedBootUntilRelease()",
        "registrationLossClosesAccessBeforeInventoryDelivery()",
        "releasedHoldCannotShutDownReplacement(delayedCallback:)",
        "releasedRestartKeepsDeveloperDeviceRunning()",
        "releasedStartMarkerSurvivesUntilTheRightOwnerFinishes(alreadyRunning:)",
        "repeatedBootRequiresOriginalShutdownMarker()",
        "repeatedColdStartCountsUntilRunningThenStopped()",
        "repeatedFleetStartKeepsTheOriginalColdMarker()",
        "renewalRechecksAfterScopeLookup(change:)",
        "finalPermissionLookupCannotReviveAnExpiredWorker()",
        "revokedClaimDoesNotConsumeCapacity(singleUse:)",
        "revokedStartCannotReserveBoot(restart:)",
        "staleRenewalPreservesTheOriginalDeadline()",
        "startRechecksAfterRegistration(cancel:)",
        "restartDuringShutdownCannotTakeTheReleasedDevice()",
        "shutdownMarkersRefuseLinksAndNeverRemoveSubstitutedDirectories()",
        "singleUseHostSealsBeforeTeardownEvenWithoutBoot()",
        "unusedWorkerExpiresOnceEvenWhenTheTimerAndFirstClaimRace()",
        "pressureAndFirstClaimAreMutuallyExclusive()",
        "pressureOnlyRetiresAnArmedIdlePrivateGuest(emulator:)",
        "workerCapacityIsCheckedAtGrantWithoutDisruptingAnOwner(warm:)",
        "workerThatExpiresDuringTheCapacityCheckCannotBeGranted()",
    ),
}


def check(reports, required=REQUIRED):
    passed = Counter()
    for report in reports:
        for case in ET.parse(report).iter("testcase"):
            key = (case.get("classname"), case.get("name"))
            if key[1] not in required.get(key[0], ()):
                continue
            if any(child.tag in ("skipped", "failure", "error") for child in case):
                raise ValueError(f"Incomplete {key[0]}.{key[1]}")
            passed[key] += 1
    for suite, names in required.items():
        for name in names:
            if passed[suite, name] != 1:
                raise ValueError(f"Expected one successful {suite}.{name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--emulator", dest="required", action="store_const", const=EMULATOR)
    group.add_argument("--identity", dest="required", action="store_const", const=IDENTITY)
    group.add_argument("--link", dest="required", action="store_const", const=LINK)
    group.add_argument("--leases", dest="required", action="store_const", const=LEASES)
    group.add_argument("--slots", dest="required", action="store_const", const=SLOTS)
    group.add_argument("--simulator", dest="required", action="store_const", const=SIMULATOR)
    group.add_argument("--clipboard", dest="required", action="store_const", const=CLIPBOARD)
    parser.add_argument("reports", nargs="+")
    args = parser.parse_args()
    required = args.required or REQUIRED
    check(args.reports, required)
    for suite, names in required.items():
        print(f"{suite} verified {len(names)} of {len(names)} required")
