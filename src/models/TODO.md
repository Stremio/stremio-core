# TODO - ProfilesManager

## Completed

- [x] Fix duplicate getAll requests when loading the ManageProfiles route
  - **Root cause 1**: `useProfilesManager` re-created Load action when profileId changed
  - **Root cause 2**: `profiles_manager.rs` Load handler rebuilt profiles with `addons: None`, wiping existing data
  - **Fix (Frontend)**: Stable Load action (no profileId dep), dispatch `ProfileSelected` on subsequent changes
  - **Fix (Rust)**: Only rebuild profiles if `self.profiles.is_empty()`
  
- [x] Fix unnecessary getAll when switching selected profile  
  - **Fix**: ProfileSelected action doesn't trigger API calls - now used for profile switching
  
- [x] getAll should only happen when:
  1. We have no profiles data loaded (`p.addons.is_none()`)
  2. Initial page load
  - **Status**: Implemented correctly with the above fixes
