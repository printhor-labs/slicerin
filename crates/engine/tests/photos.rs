//! Whether photos are good, while they are taken.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use slicerin_engine::{
    Bytes, CheckPhotos, NamedFile, PhotoCheck, PhotoHint, PhotoStep, PhotoVerdict, Session,
    check_looks, look_at_frame, look_at_photo,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

/// Photos of a ring around an object, 18° from each other.
const FILES: [&[u8]; 6] = [
    include_bytes!("../../../fixtures/photos/00.jpg"),
    include_bytes!("../../../fixtures/photos/01.jpg"),
    include_bytes!("../../../fixtures/photos/02.jpg"),
    include_bytes!("../../../fixtures/photos/03.jpg"),
    include_bytes!("../../../fixtures/photos/04.jpg"),
    include_bytes!("../../../fixtures/photos/05.jpg"),
];

fn check(photos: &[&[u8]]) -> PhotoCheck {
    let named = photos.iter().enumerate().map(|(i, content)| NamedFile {
        name: format!("{i}.jpg"),
        content: Bytes(content.to_vec()),
    });
    let request = CheckPhotos {
        photos: named.collect(),
    };
    Session::default().run(&request, &()).unwrap()
}

fn verdicts(found: &PhotoCheck) -> Vec<PhotoVerdict> {
    found.photos.iter().map(|photo| photo.verdict).collect()
}

#[test]
fn each_photo_is_compared_with_the_others() {
    use PhotoVerdict::{Apart, Good, Repeated, Unreadable};

    assert_eq!(check(&[]).next, PhotoStep::Start);
    let found = check(&FILES);
    assert_eq!(verdicts(&found), [Good; 6]);
    assert_eq!((found.good, found.next), (6, PhotoStep::GoAround));
    for photo in &found.photos {
        let step = photo.nearest_deg.unwrap();
        assert!((10.0..22.0).contains(&step), "{step}");
    }
    // They are on one side, and the rest is missing.
    let [gap] = found.gaps[..] else {
        panic!("{:?}", found.gaps)
    };
    assert!((265.0..275.0).contains(&gap.width_deg), "{gap:?}");

    let found = check(&[FILES[0], FILES[0], FILES[4], b"\xff\xd8\xffno photo"]);
    assert_eq!(verdicts(&found), [Good, Repeated, Apart, Unreadable]);
    assert_eq!(found.good, 3);
    // Without the first one, the second one is not a repetition.
    let rest = found.without(0);
    assert_eq!(verdicts(&rest)[1..], [Apart, Unreadable]);
    assert_ne!(verdicts(&rest)[0], Repeated);
}

#[test]
fn the_camera_is_told_where_to_go() {
    let looks = FILES.map(|file| (String::new(), look_at_photo(file, 0).0));
    let alone = |i: usize| check_looks(&looks[i..=i]).photos[0].clone();
    let first = check_looks(&looks[..1]);
    assert_eq!(PhotoCheck::default().hint(&alone(0)), PhotoHint::Take);
    assert_eq!(first.hint(&alone(0)), PhotoHint::MoveOn);
    assert_eq!(first.hint(&alone(1)), PhotoHint::Take);
    assert_eq!(first.hint(&alone(4)), PhotoHint::GoBack);
    let nothing = [(String::new(), look_at_frame(64, 48, vec![9; 64 * 48]))];
    let nothing = check_looks(&nothing).photos[0].clone();
    let expected = PhotoHint::Problem(PhotoVerdict::FewMarks);
    assert_eq!(first.hint(&nothing), expected);
}

#[test]
fn a_photo_gives_a_small_picture() {
    let (_, small) = look_at_photo(FILES[0], 96);
    let small = small.unwrap();
    assert!(small.width == 96 && small.height < 96);
    assert_eq!(small.rgb.0.len(), 3 * small.width * small.height);
    assert_eq!(look_at_photo(b"no photo", 96).1, None);
}
