"""Offline tests only. Never contact a provider or a workflow engine."""
import unittest
import film

class FilmTests(unittest.TestCase):
    def setUp(self):
        self.doc=dict(title='RND-23 — Inventory',tasks=[dict(title='Show inventory',status='done'),dict(title='Try items',status='paused')])
    def test_snapshot(self):
        p=film.story(self.doc)
        self.assertEqual((p['done'],p['total'],len(p['beats'])),(1,2,8))
        self.assertIn('attention',p['beats'][-1]['voice'])
        self.assertNotIn('RESCUE',p['headline'])
    def test_screen_and_script_are_bounded(self):
        self.doc['tasks'][0]['title']='Authorization: token abcdefghijklmnopqrstuvwxyz'
        self.doc['title']='https://example.com/private?credential=123'
        self.doc['draft']=dict(beats=[dict(voice='/Users/me/private',label='leak')]*7,lines=['import os','open(secret)'])
        text=str(film.story(self.doc))
        for private in ['abcdefghijklmnopqrstuvwxyz','/Users','example.com','import os']:
            self.assertNotIn(private,text)
    def test_valid_draft_preserves_factual_ending(self):
        self.doc['draft']=dict(beats=[dict(voice='What does this button do?',label='Press it')]*7,lines=['TryItem();','Update();'])
        p=film.story(self.doc)
        self.assertEqual(p['beats'][0]['label'],'PRESS IT')
        self.assertIn('1 of 2 tasks are done. One needs attention.',p['beats'][-1]['voice'])
        self.assertEqual(p['lines'][1],'Update();')
    def test_single_step(self):
        self.doc['tasks']=self.doc['tasks'][:1]
        p=film.story(self.doc)
        self.assertIn('The task is done.',p['beats'][-1]['voice'])
        self.assertNotIn('1 tasks',str(p))
    def test_all_eight_scenes_render(self):
        p=film.story(self.doc)
        for i in range(8):
            im=film.frame(p,i,1.5,3.0,[0.3,0.7]);self.assertEqual(im.size,(1280,720))
    def test_reconstruction_has_uneven_keystrokes(self):
        times=film.reveal('var hero = ReadInput();',4,3)
        self.assertEqual(times,sorted(times))
        self.assertLess(times[-1],4)
        self.assertGreater(len({round(t-s,3) for s,t in zip(times,times[1:])}),6)
if __name__=='__main__':unittest.main()
