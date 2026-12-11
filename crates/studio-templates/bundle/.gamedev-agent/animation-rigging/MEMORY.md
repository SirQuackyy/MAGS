# Animation & Rigging MEMORY

## Standard bone naming conventions
- (example) Humanoid: `Hips`, `Spine`, `Chest`, `Neck`, `Head`, `Shoulder_L/R`, `UpperArm_L/R`, `LowerArm_L/R`, `Hand_L/R`, `UpperLeg_L/R`, `LowerLeg_L/R`, `Foot_L/R`, `Toes_L/R`.

## Animation event marker names
- (example) `OnHitboxEnable`, `OnHitboxDisable`, `OnFootstep` (param: `L`/`R`), `OnCastRelease`.

## Blend-tree parameter names
- (example) `Speed` (float m/s), `MoveX`/`MoveY` (float −1..1), `IsGrounded` (bool), `Attack` (trigger).

## Retargeting fixes
- (example) Tripo-generated rigs: rename `mixamorig:` prefixes and rotate Hips −90° X before retargeting.

## Frame-rate decision
- (example) Third-person character set exports at 30 FPS.
