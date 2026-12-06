#!/bin/bash
# Writes a minimal Xcode project for Notes Demo, so Tether's Build & Run (`build_and_run`, which
# runs xcodebuild) can build it. record.sh's loop scene uses it; nothing it writes is committed.
#
#   Tools/NotesDemo/loop-project.sh <folder>
#
# The folder gets NotesDemo.xcodeproj (one iOS app target and a shared scheme, both "NotesDemo",
# bundle identifier com.example.NotesDemo, signed ad hoc, iOS 26) and NotesDemo/NotesDemo.swift,
# a copy of the tracked source that the scene then edits as the agent would. The tracked source
# is never edited. Prints the path of the project.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
folder="${1:?usage: loop-project.sh <folder>}"
mkdir -p "$folder/NotesDemo" "$folder/NotesDemo.xcodeproj/xcshareddata/xcschemes"
folder="$(cd "$folder" && pwd)"
cp "$here/NotesDemo.swift" "$folder/NotesDemo/NotesDemo.swift"

# Object identifiers are any 24 hex digits unique in the file; these spell out what they are.
cat > "$folder/NotesDemo.xcodeproj/project.pbxproj" <<'PBXPROJ'
// !$*UTF8*$!
{
	archiveVersion = 1;
	classes = {
	};
	objectVersion = 77;
	objects = {
		A0000000000000000000F001 /* NotesDemo.swift in Sources */ = {isa = PBXBuildFile; fileRef = A0000000000000000000F000 /* NotesDemo.swift */; };
		A0000000000000000000F000 /* NotesDemo.swift */ = {isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = NotesDemo.swift; sourceTree = "<group>"; };
		A0000000000000000000A000 /* NotesDemo.app */ = {isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = NotesDemo.app; sourceTree = BUILT_PRODUCTS_DIR; };
		A0000000000000000000B000 /* Sources */ = {isa = PBXSourcesBuildPhase; buildActionMask = 2147483647; files = (A0000000000000000000F001 /* NotesDemo.swift in Sources */, ); runOnlyForDeploymentPostprocessing = 0; };
		A0000000000000000000C000 = {isa = PBXGroup; children = (A0000000000000000000C001 /* NotesDemo */, A0000000000000000000C002 /* Products */, ); sourceTree = "<group>"; };
		A0000000000000000000C001 /* NotesDemo */ = {isa = PBXGroup; children = (A0000000000000000000F000 /* NotesDemo.swift */, ); path = NotesDemo; sourceTree = "<group>"; };
		A0000000000000000000C002 /* Products */ = {isa = PBXGroup; children = (A0000000000000000000A000 /* NotesDemo.app */, ); name = Products; sourceTree = "<group>"; };
		A0000000000000000000D000 /* NotesDemo */ = {
			isa = PBXNativeTarget;
			buildConfigurationList = A0000000000000000000E010 /* Build configuration list for PBXNativeTarget "NotesDemo" */;
			buildPhases = (A0000000000000000000B000 /* Sources */, );
			buildRules = ( );
			dependencies = ( );
			name = NotesDemo;
			productName = NotesDemo;
			productReference = A0000000000000000000A000 /* NotesDemo.app */;
			productType = "com.apple.product-type.application";
		};
		A0000000000000000000D100 /* Project object */ = {
			isa = PBXProject;
			attributes = {BuildIndependentTargetsInParallel = 1; LastSwiftUpdateCheck = 2600; LastUpgradeCheck = 2600; };
			buildConfigurationList = A0000000000000000000E000 /* Build configuration list for PBXProject "NotesDemo" */;
			developmentRegion = en;
			hasScannedForEncodings = 0;
			knownRegions = (en, Base, );
			mainGroup = A0000000000000000000C000;
			minimizedProjectReferenceProxies = 1;
			productRefGroup = A0000000000000000000C002 /* Products */;
			projectDirPath = "";
			projectRoot = "";
			targets = (A0000000000000000000D000 /* NotesDemo */, );
		};
		A0000000000000000000E001 /* Debug */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				IPHONEOS_DEPLOYMENT_TARGET = 26.0;
				ONLY_ACTIVE_ARCH = YES;
				SDKROOT = iphoneos;
				SWIFT_OPTIMIZATION_LEVEL = "-Onone";
				DEBUG_INFORMATION_FORMAT = dwarf;
				ENABLE_TESTABILITY = YES;
			};
			name = Debug;
		};
		A0000000000000000000E002 /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				IPHONEOS_DEPLOYMENT_TARGET = 26.0;
				SDKROOT = iphoneos;
				SWIFT_COMPILATION_MODE = wholemodule;
			};
			name = Release;
		};
		A0000000000000000000E011 /* Debug */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				CODE_SIGN_IDENTITY = "-";
				CODE_SIGN_STYLE = Manual;
				ENABLE_DEBUG_DYLIB = NO;
				ENABLE_PREVIEWS = NO;
				GENERATE_INFOPLIST_FILE = YES;
				INFOPLIST_KEY_CFBundleDisplayName = "Notes Demo";
				INFOPLIST_KEY_UIApplicationSceneManifest_Generation = YES;
				INFOPLIST_KEY_UILaunchScreen_Generation = YES;
				INFOPLIST_KEY_UIUserInterfaceStyle = Light;
				MARKETING_VERSION = 1.0;
				CURRENT_PROJECT_VERSION = 1;
				PRODUCT_BUNDLE_IDENTIFIER = com.example.NotesDemo;
				PRODUCT_NAME = NotesDemo;
				SUPPORTED_PLATFORMS = "iphoneos iphonesimulator";
				SWIFT_VERSION = 6.0;
				TARGETED_DEVICE_FAMILY = "1,2";
			};
			name = Debug;
		};
		A0000000000000000000E012 /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				CODE_SIGN_IDENTITY = "-";
				CODE_SIGN_STYLE = Manual;
				ENABLE_DEBUG_DYLIB = NO;
				ENABLE_PREVIEWS = NO;
				GENERATE_INFOPLIST_FILE = YES;
				INFOPLIST_KEY_CFBundleDisplayName = "Notes Demo";
				INFOPLIST_KEY_UIApplicationSceneManifest_Generation = YES;
				INFOPLIST_KEY_UILaunchScreen_Generation = YES;
				INFOPLIST_KEY_UIUserInterfaceStyle = Light;
				MARKETING_VERSION = 1.0;
				CURRENT_PROJECT_VERSION = 1;
				PRODUCT_BUNDLE_IDENTIFIER = com.example.NotesDemo;
				PRODUCT_NAME = NotesDemo;
				SUPPORTED_PLATFORMS = "iphoneos iphonesimulator";
				SWIFT_VERSION = 6.0;
				TARGETED_DEVICE_FAMILY = "1,2";
			};
			name = Release;
		};
		A0000000000000000000E000 /* Build configuration list for PBXProject "NotesDemo" */ = {isa = XCConfigurationList; buildConfigurations = (A0000000000000000000E001 /* Debug */, A0000000000000000000E002 /* Release */, ); defaultConfigurationIsVisible = 0; defaultConfigurationName = Debug; };
		A0000000000000000000E010 /* Build configuration list for PBXNativeTarget "NotesDemo" */ = {isa = XCConfigurationList; buildConfigurations = (A0000000000000000000E011 /* Debug */, A0000000000000000000E012 /* Release */, ); defaultConfigurationIsVisible = 0; defaultConfigurationName = Debug; };
	};
	rootObject = A0000000000000000000D100 /* Project object */;
}
PBXPROJ

cat > "$folder/NotesDemo.xcodeproj/xcshareddata/xcschemes/NotesDemo.xcscheme" <<'SCHEME'
<?xml version="1.0" encoding="UTF-8"?>
<Scheme LastUpgradeVersion = "2600" version = "1.7">
   <BuildAction parallelizeBuildables = "YES" buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry buildForTesting = "YES" buildForRunning = "YES" buildForProfiling = "YES" buildForArchiving = "YES" buildForAnalyzing = "YES">
            <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "A0000000000000000000D000" BuildableName = "NotesDemo.app" BlueprintName = "NotesDemo" ReferencedContainer = "container:NotesDemo.xcodeproj">
            </BuildableReference>
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <LaunchAction buildConfiguration = "Debug" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" launchStyle = "0" useCustomWorkingDirectory = "NO" ignoresPersistentStateOnLaunch = "NO" debugDocumentVersioning = "YES" debugServiceExtension = "internal" allowLocationSimulation = "YES">
      <BuildableProductRunnable runnableDebuggingMode = "0">
         <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "A0000000000000000000D000" BuildableName = "NotesDemo.app" BlueprintName = "NotesDemo" ReferencedContainer = "container:NotesDemo.xcodeproj">
         </BuildableReference>
      </BuildableProductRunnable>
   </LaunchAction>
</Scheme>
SCHEME

echo "$folder/NotesDemo.xcodeproj"
