//! Host interface and native signature table for `.sx` scripts.

use std::collections::BTreeMap;

use crate::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    Proven,
    High,
    Heuristic,
    Guess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetType {
    Int,
    Float,
    Str,
    Handle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeSig {
    /// `None` means variadic (`stack_delta == 0x1000`, `argc` pushed last).
    pub arity: Option<usize>,
    pub ret: usize,
    pub ret_types: &'static [RetType],
    pub confidence: Confidence,
    pub note: &'static str,
}

const RET_NONE: &[RetType] = &[];
const RET_INT: &[RetType] = &[RetType::Int];
const RET_FLOAT: &[RetType] = &[RetType::Float];
const RET_STR: &[RetType] = &[RetType::Str];
const RET_HANDLE: &[RetType] = &[RetType::Handle];
const RET_VEC3: &[RetType] = &[RetType::Float, RetType::Float, RetType::Float];
const RET_NAVMESH_FOLLOW: &[RetType] = &[RetType::Int, RetType::Float, RetType::Float];

/// Signatures read from the native's handler in Wilbur.exe (R1 K3, docs/exe-natives.md),
/// for natives whose stack-delta heuristic split arguments and results wrongly.
fn exe_signature(name: &str) -> Option<NativeSig> {
    use RetType::{Float as F, Handle as H, Int as I};
    let (arity, ret_types, note): (usize, &'static [RetType], &'static str) = match name {
        "ActionInProgressOther" => (2, &[I], "Wilbur.exe handler 0x55f1b0"),
        "ActorCategoryPositiveMatch" => (2, &[I], "Wilbur.exe handler 0x5bead0"),
        "ActorGetBodyToWorld" => (
            1,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x5c0290",
        ),
        "ActorGetOrientation" => (
            1,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x5c0a70",
        ),
        "Affliction_Afflicted" => (2, &[I], "Wilbur.exe handler 0x5dbb60"),
        "AicbtAddTarget" => (3, &[I], "Wilbur.exe handler 0x41d790"),
        "AicbtReset" => (0, &[], "Wilbur.exe handler 0x41d920"),
        "AicbtSetTargetOffset" => (4, &[I], "Wilbur.exe handler 0x41d7e0"),
        "ArrayAdd" => (2, &[I], "Wilbur.exe handler 0x4a2870"),
        "ArrayGet" => (2, &[I, F], "Wilbur.exe handler 0x4a2970"),
        "BallisticCalculateFromYVel" => (8, &[F, F], "Wilbur.exe handler 0x53ac40"),
        "CBHudStop" => (0, &[], "Wilbur.exe handler 0x41dae0"),
        "CBHudTextAdd" => (2, &[I], "Wilbur.exe handler 0x41dbc0"),
        "Clamp" => (3, &[F], "Wilbur.exe handler 0x538ac0"),
        "Cover_GetBestPosition" => (3, &[F, F, F], "Wilbur.exe handler 0x6168a0"),
        "FadeIn" => (0, &[], "Wilbur.exe handler 0x676960"),
        "GetHitReactParameters" => (1, &[I, F, F, F, F, F, H], "Wilbur.exe handler 0x41df00"),
        "GetMotionInt" => (2, &[I], "Wilbur.exe handler 0x676a90"),
        "GetPropertyFloat" => (2, &[F], "Wilbur.exe handler 0x5dbf90"),
        "GetPropertyVector" => (2, &[F, F, F], "Wilbur.exe handler 0x5dc6d0"),
        "GetWeaponBone" => (2, &[I], "Wilbur.exe handler 0x536210"),
        "HaloAddDynamic" => (18, &[I], "Wilbur.exe handler 0x53d5c0"),
        "HamsterBallStart" => (0, &[], "Wilbur.exe handler 0x41ddb0"),
        "HasComponent" => (2, &[I], "Wilbur.exe handler 0x5dbf00"),
        "HasProperty" => (2, &[I], "Wilbur.exe handler 0x5dbf50"),
        "HasVoiceSet" => (2, &[I], "Wilbur.exe handler 0x538470"),
        "InstanceGetBodyToWorld" => (
            1,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x678cd0",
        ),
        "InterpolateCubic" => (3, &[F], "Wilbur.exe handler 0x538b40"),
        "InterpolateCubicDerivativeVec3" => (7, &[F, F, F], "Wilbur.exe handler 0x53cf70"),
        "InterpolateCubicVec3" => (7, &[F, F, F], "Wilbur.exe handler 0x53ad40"),
        "IsStreamedActorDataReady" => (1, &[I], "Wilbur.exe handler 0x5bfc90"),
        "JukeboxNextTrack" => (0, &[], "Wilbur.exe handler 0x5397f0"),
        "LinearMap" => (5, &[F], "Wilbur.exe handler 0x538960"),
        "LinearMapClamped" => (5, &[F], "Wilbur.exe handler 0x5389d0"),
        "Matrix3x3GetFacingVector" => (9, &[F, F, F], "Wilbur.exe handler 0x683aa0"),
        "Matrix3x3Multiply" => (
            18,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x683770",
        ),
        "Matrix3x3MultiplyVector" => (12, &[F, F, F], "Wilbur.exe handler 0x6838f0"),
        "Matrix3x3Rotate" => (
            12,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x683360",
        ),
        "Matrix3x3RotateAxisAngle" => (
            13,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x6834c0",
        ),
        "Matrix3x3SetRow0" => (
            12,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x683be0",
        ),
        "Matrix3x3SetRow1" => (
            12,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x683ca0",
        ),
        "Matrix3x3SetRow2" => (
            12,
            &[F, F, F, F, F, F, F, F, F],
            "Wilbur.exe handler 0x683d50",
        ),
        "max" => (2, &[F], "Wilbur.exe handler 0x682e00"),
        "min" => (2, &[F], "Wilbur.exe handler 0x682e50"),
        "MiniHamsterHudFree" => (0, &[], "Wilbur.exe handler 0x41d9d0"),
        "MiniHamsterHudStartGameTimer" => (0, &[], "Wilbur.exe handler 0x41da10"),
        "MiniHamsterHudStop" => (0, &[], "Wilbur.exe handler 0x41da90"),
        "MoveToZero" => (2, &[F], "Wilbur.exe handler 0x682f40"),
        "Path_NearestDistance" => (4, &[F], "Wilbur.exe handler 0x615fe0"),
        "Path_PointFromDistance" => (2, &[F, F, F], "Wilbur.exe handler 0x6165e0"),
        "Path_PointFromT" => (2, &[F, F, F], "Wilbur.exe handler 0x616660"),
        "Path_TangentFromDistance" => (2, &[F, F, F], "Wilbur.exe handler 0x616700"),
        "Path_TangentFromT" => (2, &[F, F, F], "Wilbur.exe handler 0x616780"),
        "PathConnection_ConnectToClosestPoint" => (4, &[F, F, F], "Wilbur.exe handler 0x615e80"),
        "PathFollower_GetPoint" => (2, &[F, F, F], "Wilbur.exe handler 0x539800"),
        "PathFollower_GetTangent" => (2, &[F, F, F], "Wilbur.exe handler 0x539880"),
        "SameSign" => (2, &[I], "Wilbur.exe handler 0x682f90"),
        "ShowHud" => (0, &[], "Wilbur.exe handler 0x539dd0"),
        "SmoothMap" => (5, &[F], "Wilbur.exe handler 0x53abd0"),
        "SpawnerGetHeadingFromLookAtPoint" => (6, &[F], "Wilbur.exe handler 0x5c0900"),
        "SpawnerOwnerManager_GetAliveRevivable" => (2, &[I], "Wilbur.exe handler 0x53b200"),
        "StrChar" => (2, &[I], "Wilbur.exe handler 0x536690"),
        "StreamChangeVolume" => (2, &[I], "Wilbur.exe handler 0x57e2b0"),
        "Vector3CrossProduct" => (6, &[F, F, F], "Wilbur.exe handler 0x6830d0"),
        "Vector3Rotate" => (6, &[F, F, F], "Wilbur.exe handler 0x683e00"),
        "Vector3RotateAxisAngle" => (7, &[F, F, F], "Wilbur.exe handler 0x683220"),
        "ViewLock" => (0, &[], "Wilbur.exe handler 0x55f3d0"),
        "ArrayRemove" => (
            2,
            &[I],
            "Wilbur.exe handler 0x4a2a30 (2/1 path, matches script delta)",
        ),
        // The handler's direct path pops and pushes nothing; its other paths run through
        // SecuROM. The script's stack change is 0, and the delta heuristic's 1/1 made the
        // `AieSfxStopAll()` in antsmall.sx's SideSpinFinish underflow once R2 removed a leak.
        "AieSfxStopAll" => (0, &[], "Wilbur.exe handler 0x537b30 (0/0 path)"),
        // Called by scripts but not registered anywhere in Wilbur.exe: no-ops.
        "ResetAvatarClothes" | "Participant_GetTeam" => (0, &[], "not in Wilbur.exe"),
        "ChangeAvatarClothes" => (1, &[], "not in Wilbur.exe"),
        // Cheap natives (docs/exe-notes.md "Cheap natives"). The "?" pushes in the arity
        // table are CRT or SecuROM calls, which never touch the script stack.
        "HashCreate" => (0, &[I], "Wilbur.exe handler 0x4a2d40"),
        "HashFind" => (2, &[I, F], "Wilbur.exe handler 0x4a2d60"),
        "HashAdd" => (3, &[I], "Wilbur.exe handler 0x4a2ed0"),
        "HashRemove" => (2, &[I], "Wilbur.exe handler 0x4a2f20"),
        "HashClear" => (1, &[], "Wilbur.exe handler 0x4a2f50"),
        "HashDestroy" => (1, &[], "Wilbur.exe handler 0x4a2f70"),
        "StrCmpI" => (2, &[I], "Wilbur.exe handler 0x536660"),
        "ActorGetPositionY" => (1, &[F], "Wilbur.exe handler 0x5be4c0"),
        "ActorGetVelocity" => (1, &[F, F, F], "Wilbur.exe handler 0x5be6a0"),
        "ActorSetVelocity" => (4, &[], "Wilbur.exe handler 0x5be6c0"),
        "ActorScale" => (4, &[], "Wilbur.exe handler 0x5be200"),
        "ActorGetScale" => (1, &[F, F, F], "Wilbur.exe handler 0x5bf500"),
        "ActorIsValid" => (1, &[I], "Wilbur.exe handler 0x5bff80"),
        "ActorValid" => (1, &[I], "Wilbur.exe handler 0x5be110"),
        "ActorGetInstanceName" => (1, &[RetType::Str], "Wilbur.exe handler 0x5bf200"),
        "FindActorByInstanceNameNoAssert" => (1, &[H], "Wilbur.exe handler 0x5be9a0"),
        "sin" | "asin" | "cos" | "acos" | "sqrt" | "exp" | "floor" | "ceil" | "round" | "frac"
        | "trunc" => (1, &[F], "Wilbur.exe handlers 0x682ad0..0x682da0"),
        "sincos" => (1, &[F, F], "Wilbur.exe handler 0x682bf0"),
        "pow" => (2, &[F], "Wilbur.exe handler 0x682c30"),
        "mod" => (2, &[F], "Wilbur.exe handler 0x682d30"),
        // R3 natives (docs/exe-notes.md "R3"). Script call sites leave the same stack
        // change; the heuristic had split arguments and results wrongly for most.
        "AicbtRemoveTarget" => (1, &[I], "Wilbur.exe handler 0x41d8a0"),
        "CameraBotUpdateSpotlight" => (6, &[I], "Wilbur.exe handler 0x4206e0 (6/1 path)"),
        "NavMeshTestPoint" => (3, &[I, F, F, F], "Wilbur.exe handler 0x41ead0"),
        "GetGroundHeightBelowPointExclude" => (4, &[F], "Wilbur.exe handler 0x53fc10"),
        "StreamUpdatePosition" => (2, &[], "Wilbur.exe handler 0x57e2f0"),
        "GetBonePosition" => (2, &[F, F, F], "Wilbur.exe handler 0x53a520"),
        "GetBoneEndPosition" => (2, &[F, F, F], "Wilbur.exe handler 0x53a590"),
        "GetBoneDirection" => (2, &[F, F, F], "Wilbur.exe handler 0x53e920"),
        "SniperAntHoverPoint" => (8, &[], "Wilbur.exe handler 0x41d1c0"),
        "SniperAntMoveToId" => (1, &[], "Wilbur.exe handler 0x41d250"),
        "SniperAntIsAtHoverPoint" => (0, &[I], "Wilbur.exe handler 0x41d280"),
        _ => return None,
    };
    Some(NativeSig {
        arity: Some(arity),
        ret: ret_types.len(),
        ret_types,
        confidence: Confidence::Proven,
        note,
    })
}

/// Looks up a native's `(arity, ret)` signature, falling back to `stack_delta` heuristics.
pub fn signature(name: &str, stack_delta: i32) -> NativeSig {
    if let Some(sig) = exe_signature(name) {
        return sig;
    }
    let explicit = match name {
        "MotionEnded" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "bool result used in branches (861 sites)",
        )),
        "EndAction" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::High,
            "void (delta -2, never consumed)",
        )),
        "SetAction" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::High,
            "void (delta -1, never consumed)",
        )),
        "ActorGetPosition" | "ActorGetVelocity" => Some((
            Some(1),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops 1 actor, pushes 3 floats (delta +2)",
        )),
        "StartAction" => Some((Some(2), 0, RET_NONE, Confidence::High, "void (delta -2)")),
        "ParmGetString" => Some((
            Some(1),
            1,
            RET_STR,
            Confidence::High,
            "pops key str, pushes string (delta 0)",
        )),
        "RegisterActionAnim" => Some((Some(5), 0, RET_NONE, Confidence::High, "void (delta -5)")),
        "StartMotion" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(name, flags, blend) (delta -3)",
        )),
        "SendMessageToAll" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(msg, data) (delta -2)",
        )),
        "SetPersistentGlobalData" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(key, val) (delta -2)",
        )),
        "AttachComponent" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(actor, comp) (delta -2)",
        )),
        "ParmGetInt" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops key str, pushes int (delta 0)",
        )),
        "SfxPlay" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::High,
            "void(name) (delta -1)",
        )),
        "SendMessageToActor" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(actor, msg, data) (delta -3)",
        )),
        "sprintf" | "BufferSize" | "PackBuffer" | "UnpackBuffer" => Some((
            None,
            1,
            RET_STR,
            Confidence::Proven,
            "variadic (0x1000), pops argc+1, pushes 1",
        )),
        "ActionInProgress" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "bool result (delta 0)",
        )),
        "ParmGetFloat" => Some((
            Some(1),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops key str, pushes float (delta 0)",
        )),
        "GameTime" => Some((
            Some(0),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "0-arg float (delta +1)",
        )),
        "AnimFrame" => Some((Some(1), 1, RET_INT, Confidence::High, "int frame (delta 0)")),
        "GetPersistentGlobalData" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops key str, pushes value (delta 0)",
        )),
        "Vector3Sub" | "Vector3Add" | "Vector3Cross" => Some((
            Some(6),
            3,
            RET_VEC3,
            Confidence::High,
            "pops two vec3s (6), pushes vec3 (3) (delta -3)",
        )),
        "Vector3Scale" => Some((
            Some(4),
            3,
            RET_VEC3,
            Confidence::High,
            "pops vec3+scalar (4), pushes vec3 (3) (delta -1)",
        )),
        "Vector3Normalize" => Some((
            Some(3),
            3,
            RET_VEC3,
            Confidence::High,
            "pops vec3 (3), pushes vec3 (3) (delta 0)",
        )),
        "ActorGetRotationY" => Some((
            Some(1),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops actor (1), pushes world yaw in radians (delta 0)",
        )),
        "AngleDelta" => Some((
            Some(2),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops (from, to) (2), pushes wrapped to - from (delta -1)",
        )),
        "NormalAngle" | "Sign" => Some((
            Some(1),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops 1 float, pushes float (delta 0)",
        )),
        "RotateToYVel" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::High,
            "pops (actor, yaw, rad/s) (3), void (delta -3)",
        )),
        "Vector3Length" | "Vector3LengthSquared" => Some((
            Some(3),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops vec3 (3), pushes float (1) (delta -2)",
        )),
        "MotionExists" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "bool result (delta 0)",
        )),
        "GetRandomReal" => Some((
            Some(2),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops min, max (2), pushes float (1) (delta -1)",
        )),
        "GetRandomInt" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::High,
            "pops min, max (2), pushes int (1) (delta -1)",
        )),
        "RouteMessageToFunction" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(msg, fn_name) (delta -2)",
        )),
        "Players_GetActor" => Some((
            Some(1),
            1,
            RET_HANDLE,
            Confidence::High,
            "pops index (1), pushes handle (1) (delta 0)",
        )),
        "Players_GetAvatar" => Some((
            Some(0),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "0-arg handle (delta +1)",
        )),
        "SfxInit"
        | "ActorSetShutdownDistanceToMax"
        | "StartMission"
        | "HideHud"
        | "ActorLighting_RequestGroundLighting"
        | "HoloCharacterCreateCamera"
        | "AiwResetWeapon"
        | "RestoreMissionStates"
        | "MoveStop"
        | "CBHudStart"
        | "MiniHamsterCreateCamera"
        | "MiniHamsterHudCreate"
        | "MiniHamsterHudStartCountDown"
        | "LookUpActorsForAllCollectibles"
        | "UseNavMesh_Init"
        | "UseNavMesh_Activate"
        | "UseNavMesh_Deactivate"
        | "AibStopTurning"
        | "AieParticleKill"
        | "StartStreamedActorCreation"
        | "AinmReset"
        | "DisassemblerFXReset"
        | "DisassemblerCenterBoundingSphere" => Some((
            Some(0),
            0,
            RET_NONE,
            Confidence::Proven,
            "0-arg void (delta 0)",
        )),
        "GetAction" => Some((
            Some(1),
            1,
            RET_STR,
            Confidence::High,
            "pops actor (1), pushes action name (delta 0)",
        )),
        "StopMotion"
        | "ActivateComponent"
        | "DeactivateComponent"
        | "SetMessageHandlerRules"
        | "ActorHide"
        | "Speak"
        | "ActorMarkForDeath"
        | "SetAnimationRate"
        | "EndGroupActions" => Some((Some(2), 0, RET_NONE, Confidence::High, "void (delta -2)")),
        "AibSetDeactive"
        | "AibTurnAtSpeed"
        | "AiwSelectWeapon"
        | "AiwUseWeaponForRounds"
        | "AiwWeaponControlEnabled"
        | "AiwAllowFriendlyFire"
        | "AieLoopedSoundStop"
        | "SniperAntSetMode"
        | "AinmSetNavMode"
        | "AinmSetNavSpeed"
        | "AinmSetNonStopWander"
        | "AicSetTerrainCollisions"
        | "AinsSetType"
        | "UseNavMesh_SetGoalRange"
        | "UseNavMesh_SetWaypointRange"
        | "UseNavMesh_SetTargetActor"
        | "MoveForward"
        | "InitializeComponents"
        | "UnsetPersistentGlobalData"
        | "MoveAllowTurn"
        | "AimSetAiSpyText"
        | "AimSetAiSpySubText"
        | "DisassemblerFXSetAlpha"
        | "DisassemblerCrateCableHack"
        | "MoveAllowForward" => Some((Some(1), 0, RET_NONE, Confidence::High, "void (delta -1)")),
        "UseNavMesh_SetTarget"
        | "AinmSetStartPosition"
        | "AibTurnToPoint"
        | "AiwSetTargetPosition" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops vec3 (3), returns none (delta -3)",
        )),
        "AiwAddWeapon"
        | "AiwAddSecondaryWeapon"
        | "AiwUseWeaponAtWill"
        | "AieSfxSetVolume"
        | "AieLoopedSoundPlay"
        | "EndStreamedActorCreation" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops 2 args, returns none (delta -2)",
        )),
        "AiwSetTargetActorWithOffset" | "AiwSetTargetActorPredictWithOffset" => Some((
            Some(4),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops (actor, ox, oy, oz) (4), returns none (delta -4)",
        )),
        "AiwCreateAoe" => Some((
            Some(8),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops (name, pos3, dir3, owner) (8), returns none (delta -8)",
        )),
        "AiwGetSelectedWeaponsMaxRange" => Some((
            Some(0),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "0-arg, pushes max range float (delta +1)",
        )),
        "AieSetParticle" => Some((
            Some(5),
            1,
            RET_INT,
            Confidence::Proven,
            "pops 5 args, pushes handle (delta -4)",
        )),
        "AieSetVelocitySound" => Some((
            Some(6),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops 6 args, returns none (delta -6)",
        )),
        "UseNavMesh_GetPointOnMesh" | "AinsGetPointInsideShape" => Some((
            Some(3),
            1,
            RET_INT,
            Confidence::Proven,
            "pops vec3 (3), pushes bool (delta -2)",
        )),
        "UseNavMesh_GetPointOnMesh_Y" => Some((
            Some(4),
            1,
            RET_INT,
            Confidence::Proven,
            "pops vec3 + max_dy (4), pushes bool (delta -3)",
        )),
        "AinsMoveToPoint" => Some((
            Some(4),
            1,
            RET_INT,
            Confidence::Proven,
            "pops vec3 + speed (4), pushes bool (delta -3)",
        )),
        "UseNavMesh_Follow" => Some((
            Some(1),
            3,
            RET_NAVMESH_FOLLOW,
            Confidence::Proven,
            "pops lookahead (1), pushes (status, x, z) (delta +2)",
        )),
        "AinmGetNavMode" | "VectorList_Create" => Some((
            Some(0),
            1,
            RET_INT,
            Confidence::Proven,
            "0-arg, pushes int/id (delta +1)",
        )),
        "VectorList_Free" | "ParamaterSet_Free" | "ActorMarkForDeathForced" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops handle/id (1), returns none (delta -1)",
        )),
        "VectorList_Add" => Some((
            Some(4),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops (id, x, y, z) (4), returns none (delta -4)",
        )),
        "VectorList_Get" => Some((
            Some(2),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops (id, idx) (2), pushes vec3 (3) (delta +1)",
        )),
        "VectorList_Count"
        | "ActorList_Count"
        | "DoesNamedPointExistByName"
        | "IsActorEligibleForStreaming"
        | "SpawnerGetRandomSpawnLocation"
        | "ActorGetParamaterSetCopy" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::Proven,
            "pops 1 arg, pushes int/id (delta 0)",
        )),
        "GetNamedPoint" => Some((
            Some(1),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops name (1), pushes vec3 (3) (delta +2)",
        )),
        "ActorList_Add" | "ActorList_Remove" | "ActorList_Get" | "ActorList_Contains"
        | "GetActorIntData" | "GetPropertyInt" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::Proven,
            "pops 2 args, pushes int/handle (delta -1)",
        )),
        "SetActorIntData" | "SetPropertyInt" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops (actor, key, val) (3), returns none (delta -3)",
        )),
        "SpawnerGetModelName" => Some((
            Some(3),
            1,
            RET_STR,
            Confidence::Proven,
            "pops (spawner, param_set, prefix) (3), pushes model_name (delta -2)",
        )),
        "RegisterSpawnedActor" => Some((Some(5), 1, RET_INT, Confidence::Proven, "pops 5 args")),
        "ActorCreateFromParameterSet" => Some((
            Some(7),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "pops 7 args, pushes spawned handle (delta -6)",
        )),
        "ActorCreateFromParameterSetWithScale" => Some((
            Some(10),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "pops 10 args, pushes spawned handle (delta -9)",
        )),
        "ActorCreateFromParametersWithPrefixWithScale" => Some((
            Some(11),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "pops 11 args, pushes spawned handle (delta -10)",
        )),
        "SetPropertyBool" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::High,
            "pops (actor, name, bool) (3) (delta -3)",
        )),
        "DisassemblerFXStart" => Some((
            Some(6),
            0,
            RET_NONE,
            Confidence::Proven,
            "pops 6 FX params, returns none (delta -6)",
        )),
        "AieSfxPlay" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops name (1), pushes handle/int (delta 0)",
        )),
        "ParticleEffectCreate" => Some((Some(4), 0, RET_NONE, Confidence::High, "void (delta -4)")),
        "ParticleEmitterCreate" => Some((
            Some(4),
            1,
            RET_HANDLE,
            Confidence::High,
            "handle (delta -3)",
        )),
        "ParticleEmitterCreateFromActor" => Some((
            Some(2),
            1,
            RET_HANDLE,
            Confidence::High,
            "handle (delta -1)",
        )),
        "ParticleEmitterCreateFromActorWithScale" => Some((
            Some(3),
            1,
            RET_HANDLE,
            Confidence::High,
            "handle (delta -2)",
        )),
        "ParticleEmitterActivate"
        | "ParticleEmitterDeactivate"
        | "ParticleEmitterEnd"
        | "ParticleEmitterKill"
        | "ParticleEmitterUseMyMatrix" => {
            Some((Some(1), 0, RET_NONE, Confidence::High, "void (delta -1)"))
        }
        "ParticleEmitterIsActive" => Some((Some(1), 1, RET_INT, Confidence::High, "int (delta 0)")),
        "ParticleEmitterGetDelay" => {
            Some((Some(1), 1, RET_FLOAT, Confidence::High, "float (delta 0)"))
        }
        "ParticleEmitterSetDelay" | "ParticleEmitterSetPath" => {
            Some((Some(2), 0, RET_NONE, Confidence::High, "void (delta -2)"))
        }
        "ParticleEmitterSetLOD" => {
            Some((Some(3), 0, RET_NONE, Confidence::High, "void (delta -3)"))
        }
        "ParticleEmitterSetPosition" => {
            Some((Some(4), 0, RET_NONE, Confidence::High, "void (delta -4)"))
        }
        // Prometheus.sx pushes the emitter handle and nine `orient` floats (a 3x3 matrix).
        "ParticleEmitterSetOrientation" => Some((
            Some(10),
            0,
            RET_NONE,
            Confidence::High,
            "pops (emitter, 3x3 matrix) (10), void (delta -10)",
        )),
        "ParameterSetString" => Some((Some(3), 0, RET_NONE, Confidence::High, "void (delta -3)")),
        "ActorGetFacingVector" => Some((
            Some(1),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops 1 actor, pushes 3 floats (delta +2)",
        )),
        "FindActorByInstanceName" => Some((
            Some(1),
            1,
            RET_HANDLE,
            Confidence::High,
            "pops name (1), pushes actor handle (delta 0)",
        )),
        "Vector3DotProduct" => Some((
            Some(6),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "pops two vec3s (6), pushes float (delta -5)",
        )),
        "GetMotionFloat" | "GetNamedMotionFloat" => Some((
            Some(2),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops 2 args, pushes float (delta -1)",
        )),
        "GetInventory" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::High,
            "pops (actor, item) (2), pushes count/bool (delta -1)",
        )),
        "AddInventory" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::High,
            "pops (actor, item, count) (3), void (delta -3)",
        )),
        "IsSetPersistentGlobalData" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops key (1), pushes bool (delta 0)",
        )),
        "SetPersistentWorldData" => Some((
            Some(3),
            0,
            RET_NONE,
            Confidence::High,
            "pops (category, key, val) (3), void (delta -3)",
        )),
        "GetPersistentWorldData" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::High,
            "pops (category, key) (2), pushes int (delta -1)",
        )),
        "SetPersistentWorldSpecificData" => Some((
            Some(4),
            0,
            RET_NONE,
            Confidence::High,
            "pops (cat, key, idx, val) (4), void (delta -4)",
        )),
        "GetPersistentWorldSpecificData" => Some((
            Some(3),
            1,
            RET_INT,
            Confidence::High,
            "pops (cat, key, idx) (3), pushes int (delta -2)",
        )),
        "MissionTaskComplete" | "ClearActorsForAllCollectibles" | "ViewUnlock" => {
            Some((Some(0), 0, RET_NONE, Confidence::High, "void (delta 0)"))
        }
        // DisassemblerTarget.sx: `push_self; ActorCheckPersistentDeath` right after
        // `ActorMarkForDeathForced`, nothing consumed: it records the death, it doesn't query it.
        "ActorCheckPersistentDeath" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::High,
            "pops actor (1), void (delta -1)",
        )),
        "GetMissionState" | "GetCollectibleStateByName" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops 1 arg, pushes int (delta 0)",
        )),
        "GetMissionSayExt" => Some((
            Some(0),
            1,
            RET_STR,
            Confidence::High,
            "returns mission sayext string (delta +1)",
        )),
        // spike.sx: `push_self; push_str "dimitri"; call; store_var dimitri; jz`.
        "GetNearestActorByMissionName" => Some((
            Some(2),
            1,
            RET_HANDLE,
            Confidence::High,
            "pops (actor, ai/missionName) (2), pushes nearest actor handle (delta -1)",
        )),
        "RewardCollectibleByName"
        | "RewardCollectiblesForBeatingChargeBallOpponent"
        | "ShowMissionMessage" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::High,
            "pops 1 arg, void (delta -1)",
        )),
        "TriggerBox_ActorCount" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::Proven,
            "pops trigger handle (1), pushes occupant count (delta 0)",
        )),
        "TriggerBox_GetActor" => Some((
            Some(2),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "pops trigger handle + index (2), pushes actor handle (delta -1)",
        )),
        "Players_SetLevelWarpPoint" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(actor, warp_node) (delta -2)",
        )),
        "Players_GetActorHandle" => Some((
            Some(1),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "pops index (1), pushes actor handle (delta 0)",
        )),
        "AddHealth" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(actor, delta_hp) (delta -2)",
        )),
        "Kill" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(actor) (delta -1)",
        )),
        "SetupCheckpoint" => Some((
            Some(7),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(px, py, pz, dx, dy, dz, id) (delta -7)",
        )),
        "StartCheckpoint" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(id) (delta -1)",
        )),
        "DamageRadius" => Some((
            Some(7),
            0,
            RET_NONE,
            Confidence::High,
            "void(x, y, z, radius, dmg, ...) (delta -7)",
        )),
        "IsMultiPlayer"
        | "MoveSideAllowed"
        | "MoveForwardAllowed"
        | "AreBlastersFullyEnergized" => Some((
            Some(0),
            1,
            RET_INT,
            Confidence::Proven,
            "0-arg bool/int (delta +1)",
        )),
        "GetFrameSec" | "AipLastEnemyCollisionTime" => Some((
            Some(0),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "0-arg float (delta +1)",
        )),
        "AieKillVelocitySound" => Some((
            Some(0),
            0,
            RET_NONE,
            Confidence::High,
            "0-arg void (delta 0)",
        )),
        "SetGroundMaxTurnSpeed" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::High,
            "pops (actor, speed) (2), returns none (delta -2)",
        )),
        "ActorGetSideVector" | "ActorGetUpVector" | "ActorGetAngularVelocity" => Some((
            Some(1),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops actor (1), pushes vec3 (3) (delta +2)",
        )),
        "GetHealth" | "GetMaxHealth" | "Deg2Rad" => Some((
            Some(1),
            1,
            RET_FLOAT,
            Confidence::High,
            "pops 1 arg, pushes float (delta 0)",
        )),
        "GetFourCCIntFromString"
        | "ParmExists"
        | "IsStringNull"
        | "ActorIsHidden"
        | "TargetSelectActive"
        | "TargetRelativeModeActive"
        | "GetMunitionImpactFourCCInt" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::High,
            "pops 1 arg, pushes int/bool (delta 0)",
        )),
        "ActorIsWeaponSelectedAndVisible" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::Proven,
            "pops (actor, weapon_cc) (2), pushes bool (delta -1)",
        )),
        "SetInvulnerable" => Some((
            Some(5),
            0,
            RET_NONE,
            Confidence::High,
            "pops (actor, enable, dur, flags, sfx) (5) (delta -5)",
        )),
        "GetMunitionImpactIntersection" => Some((
            Some(1),
            3,
            RET_VEC3,
            Confidence::Proven,
            "pops impact handle (1), pushes vec3 (3) (delta +2)",
        )),
        "GetMunitionImpactDamage" => Some((
            Some(1),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "pops impact handle (1), pushes damage float (delta 0)",
        )),
        "atoi" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::High,
            "pops (str, offset) (2), pushes i32 (delta -1)",
        )),
        "FindClosestActor" | "FindInstanceByName" => Some((
            Some(1),
            1,
            RET_HANDLE,
            Confidence::High,
            "pops 1 arg, pushes handle (delta 0)",
        )),
        "atan2" => Some((
            Some(2),
            1,
            RET_FLOAT,
            Confidence::Proven,
            "pops y, x (2), pushes float (delta -1)",
        )),
        "IsComponentActive" | "GetPropertyBool" => Some((
            Some(2),
            1,
            RET_INT,
            Confidence::High,
            "pops 2 args, pushes bool (delta -1)",
        )),
        "AipSetDeactive"
        | "SetMessageDataTranslator"
        | "RemoveMessageHandler"
        | "ActorLoadMotion"
        | "ActorSetPositiveInclude"
        | "ActorSetCategoryBits"
        | "SetGroundMaxForwardSpeed"
        | "ActorSetInstanceVisRegionStatic"
        | "AipSetHearingRadius"
        | "AipSetVisualRadius"
        | "AipSetMinAggroRadius"
        | "AipSetFov"
        | "AipSetAlert" => Some((
            Some((-stack_delta).max(0) as usize),
            0,
            RET_NONE,
            Confidence::High,
            "engine/AI setter",
        )),
        "AipReset" => Some((
            Some(0),
            0,
            RET_NONE,
            Confidence::Proven,
            "0-arg void (delta 0)",
        )),
        "AipGetTargetPosition" => Some((
            Some(0),
            3,
            RET_VEC3,
            Confidence::Proven,
            "0-arg, pushes target vec3 (delta +3)",
        )),
        "AipDistanceSqrd" | "AipGetLastKnownDot" | "AipLastCollisionTime" | "AipGetHeadingTo" => {
            Some((
                Some(0),
                1,
                RET_FLOAT,
                Confidence::Proven,
                "0-arg, pushes float (delta +1)",
            ))
        }
        "AipInsight" | "AipGetAtLeastOneStimulis" => Some((
            Some(0),
            1,
            RET_INT,
            Confidence::Proven,
            "0-arg, pushes bool/int (delta +1)",
        )),
        "AipTargetHandle" => Some((
            Some(0),
            1,
            RET_HANDLE,
            Confidence::Proven,
            "0-arg, pushes handle (delta +1)",
        )),
        "AipGetRecentContact" => Some((
            Some(1),
            1,
            RET_INT,
            Confidence::Proven,
            "pops max_age, pushes bool (delta 0)",
        )),
        "SetProceduralPosition" | "RotateToPoint" | "RotateAtConstantVelocity" => Some((
            Some((-stack_delta).max(0) as usize),
            0,
            RET_NONE,
            Confidence::High,
            "transform setter",
        )),
        "EnableCollisionLayer" | "DisableCollisionLayer" => Some((
            Some(1),
            0,
            RET_NONE,
            Confidence::High,
            "void(layer): collisiontoggle.sx pushes ai/nLayer (a .dbl 0x280 object slot) and pops nothing after",
        )),
        "TriggerAnimatedInstance" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::High,
            "void(reset, immediate): animatedinstancecontrol.sx pushes two ints and pops nothing after",
        )),
        "PlayCutScene" => Some((
            Some(2),
            0,
            RET_NONE,
            Confidence::Proven,
            "void(path, flags) (delta -2)",
        )),
        "IsCutScenePlaying" => Some((
            Some(0),
            1,
            RET_INT,
            Confidence::Proven,
            "0-arg bool (delta +1)",
        )),
        "GetWorldName" => Some((
            Some(0),
            1,
            RET_STR,
            Confidence::Proven,
            "0-arg string (delta +1)",
        )),
        _ => None,
    };

    if let Some((arity, ret, ret_types, confidence, note)) = explicit {
        return NativeSig {
            arity,
            ret,
            ret_types,
            confidence,
            note,
        };
    }

    if stack_delta == 0x1000 {
        return NativeSig {
            arity: None,
            ret: 1,
            ret_types: RET_STR,
            confidence: Confidence::Proven,
            note: "variadic (0x1000)",
        };
    }
    if stack_delta >= 2 {
        let ret = if stack_delta == 2 {
            3
        } else {
            stack_delta as usize
        };
        let arity = ret - stack_delta as usize;
        return NativeSig {
            arity: Some(arity),
            ret,
            ret_types: if ret == 3 { RET_VEC3 } else { RET_INT },
            confidence: Confidence::Heuristic,
            note: "from stack_delta >= 2",
        };
    }
    if stack_delta == 1 {
        return NativeSig {
            arity: Some(0),
            ret: 1,
            ret_types: RET_INT,
            confidence: Confidence::Heuristic,
            note: "from stack_delta == +1",
        };
    }
    if stack_delta == 0 {
        return NativeSig {
            arity: Some(1),
            ret: 1,
            ret_types: RET_INT,
            confidence: Confidence::Heuristic,
            note: "from stack_delta == 0",
        };
    }
    NativeSig {
        arity: Some((-stack_delta) as usize),
        ret: 0,
        ret_types: RET_NONE,
        confidence: Confidence::Heuristic,
        note: "from stack_delta < 0",
    }
}

pub trait Host {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String>;
}

/// Default host that counts native calls, optionally logs them, and returns typed defaults.
#[derive(Debug, Default)]
pub struct StubHost {
    pub calls: BTreeMap<String, usize>,
    pub total_calls: usize,
    pub record_log: bool,
    pub log: Vec<String>,
}

impl StubHost {
    pub fn new(record_log: bool) -> Self {
        Self {
            record_log,
            ..Self::default()
        }
    }
}

impl Host for StubHost {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String> {
        *self.calls.entry(name.to_owned()).or_default() += 1;
        self.total_calls += 1;
        if self.record_log {
            let arg_list: Vec<String> = args.iter().map(|v| format!("{v}")).collect();
            self.log
                .push(format!("[{caller:#x}] {name}({})", arg_list.join(", ")));
        }
        let mut out = Vec::with_capacity(sig.ret);
        for i in 0..sig.ret {
            let ty = sig.ret_types.get(i).copied().unwrap_or(RetType::Int);
            let val = match ty {
                RetType::Int => Value::Int(0),
                RetType::Float => Value::Float(0.0),
                RetType::Str => Value::Str(String::new()),
                RetType::Handle => Value::Handle(0),
            };
            out.push(val);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_corrected_native_signatures() {
        let sfx = signature("SfxInit", 0);
        assert_eq!(sfx.arity, Some(0));
        assert_eq!(sfx.ret, 0);
        assert_eq!(sfx.confidence, Confidence::Proven);

        let avatar = signature("Players_GetAvatar", 1);
        assert_eq!(avatar.arity, Some(0));
        assert_eq!(avatar.ret, 1);
        assert_eq!(avatar.ret_types, RET_HANDLE);
        assert_eq!(avatar.confidence, Confidence::Proven);

        let nav = signature("UseNavMesh_Init", 0);
        assert_eq!(nav.arity, Some(0));
        assert_eq!(nav.ret, 0);

        let dot = signature("Vector3DotProduct", -5);
        assert_eq!(dot.arity, Some(6));
        assert_eq!(dot.ret, 1);
        assert_eq!(dot.ret_types, RET_FLOAT);

        let mf = signature("GetMotionFloat", -1);
        assert_eq!(mf.arity, Some(2));
        assert_eq!(mf.ret, 1);
        assert_eq!(mf.ret_types, RET_FLOAT);
    }
}
